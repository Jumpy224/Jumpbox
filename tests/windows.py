#!/usr/bin/env python3
"""Uses the real program on Windows, through WebView2's debugging port, against local test sites.

    pip install websocket-client; python tests/windows.py target/debug/jumpbox.exe

It has to be a debug build: only those can be told to open the port.

Run it where there's no Jumpbox profile you care about: it uses the normal one.
"""
import http.client
import http.server
import itertools
import json
import os
import pathlib
import ssl
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request

import websocket  # websocket-client

DATA = pathlib.Path(os.environ["APPDATA"]) / "Jumpbox"
SITE = "http://127.0.0.1:8099"
failed, seen, through = [], [], []

PAGE = b"""<!doctype html><title>test</title><h1>test</h1><script>
document.cookie='page='+Math.random()+';path=/';let said='';
const say=t=>{said=t};
const place=()=>navigator.geolocation.getCurrentPosition(()=>say('place ok'),e=>say('place no '+e.code),{timeout:8000});
const paste=()=>navigator.clipboard.readText().then(()=>say('paste ok'),e=>say('paste '+e.name));
const post=()=>fetch('/api?x=1',{method:'POST',headers:{'X-Test':"it's"},body:'{"a":1}'}).then(r=>say('post '+r.status));
</script>"""


FORM = b"""<!doctype html><title>sign in</title><form method=post action=/in><input name=user><input name=pass type=password><button>Go</button></form>"""


class Site(http.server.BaseHTTPRequestHandler):
    def answer(self):
        body = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode()
        seen.append({"path": self.path, "method": self.command, "cookie": self.headers.get("Cookie", ""), "test": self.headers.get("X-Test"), "body": body})
        page = self.path.split("?")[0] not in ("/api", "/third")
        out = FORM if self.path == "/login" else PAGE if page else b"{}"
        self.send_response(200)
        self.send_header("Content-Type", "text/html" if page else "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.send_header("X-Powered-By", "PHP/7.4.3")
        if page and "sid=" not in self.headers.get("Cookie", ""):
            self.send_header("Set-Cookie", f"sid={len(seen)}; Path=/; HttpOnly; Max-Age=9999")
        if self.path.startswith("/third"):
            self.send_header("Set-Cookie", "third=1; Path=/; SameSite=None; Secure; Max-Age=999")
        self.end_headers()
        self.wfile.write(out)

    do_GET = do_POST = answer

    def log_message(self, *a):
        pass


class Forward(http.server.BaseHTTPRequestHandler):
    """Stands in for Burp: passes plain requests on, and opens https with its own certificate."""

    def do_GET(self):
        through.append(self.path)
        url = urllib.parse.urlparse(self.path)
        if url.port != 8099:
            return self.send_error(502)
        c = http.client.HTTPConnection("127.0.0.1", 8099)
        c.request("GET", url.path, headers={k: v for k, v in self.headers.items() if k.lower() != "proxy-connection"})
        r = c.getresponse()
        body = r.read()
        self.send_response(r.status)
        for k, v in r.getheaders():
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def do_CONNECT(self):
        through.append(self.path)
        if not self.path.startswith("secret.example"):
            return self.send_error(502)
        self.send_response(200)
        self.end_headers()
        ctx = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        ctx.load_cert_chain("c.pem", "k.pem")
        try:
            s = ctx.wrap_socket(self.connection, server_side=True)
            s.recv(65536)
            s.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 28\r\nConnection: close\r\n\r\n<title>opened by us</title>\n")
            s.close()
        except OSError:
            pass
        self.close_connection = True

    def log_message(self, *a):
        pass


def check(what, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + what + (f"   {detail}" if not ok else ""), flush=True)
    if not ok:
        failed.append(what)


def until(f, within=20):
    end = time.time() + within
    while True:
        try:
            r = f()
        except Exception as e:  # pages come and go while we look
            r = None
            until.why = e
        if r or time.time() > end:
            return r
        time.sleep(.25)


def pages():
    """Every page in every browser process: one for everyday tabs, one for each session."""
    for f in DATA.rglob("DevToolsActivePort"):
        try:
            port = f.read_text().split()[0]
            yield from json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=2))
        except (OSError, IndexError, ValueError):
            pass


ids = itertools.count(1)


def devtools(page, method, **params):
    w = websocket.create_connection(page["webSocketDebuggerUrl"], timeout=15, suppress_origin=True)
    try:
        n = next(ids)
        w.send(json.dumps({"id": n, "method": method, "params": params}))
        while True:
            m = json.loads(w.recv())
            if m.get("id") == n:
                return m
    finally:
        w.close()


def run(page, js):
    m = devtools(page, "Runtime.evaluate", expression=js, returnByValue=True, awaitPromise=True, userGesture=True)
    r = m.get("result") or {}
    if "result" not in r or "exceptionDetails" in r:
        raise RuntimeError(json.dumps(m)[:300])
    return r["result"].get("value")


def types(page, where, text):
    """Typing, as far as the page can tell."""
    run(page, f"document.querySelector({json.dumps(where)}).focus()")
    devtools(page, "Input.insertText", text=text)


def ui(name):
    return until(lambda: next((p for p in pages() if p["url"].startswith(f"http://jumpbox.{name}/")), None))


def tab(path, session=None):
    """The tab showing `path`; with session True/False, one in an isolated session or not."""
    for f in DATA.rglob("DevToolsActivePort"):
        isolated = "sessions" in f.parts
        if session is not None and session != isolated:
            continue
        try:
            port = f.read_text().split()[0]
            for p in json.load(urllib.request.urlopen(f"http://127.0.0.1:{port}/json", timeout=2)):
                if p["url"].startswith(path):
                    return p
        except (OSError, IndexError, ValueError):
            pass


def chrome(js):
    return run(ui("chrome"), js)


def command(id):
    """Through the command palette, like someone typing it."""
    chrome("send({cmd:'key',k:'C-k'})")
    p = ui("palette")
    time.sleep(.5)
    run(p, f"send({{cmd:'run',id:{json.dumps(id)}}})")
    time.sleep(1)


def go(url):
    chrome(f"send({{cmd:'navigate',input:{json.dumps(url)}}})")


def asked():
    return chrome("document.body.classList.contains('ask') ? document.getElementById('askt').textContent : ''")


def answer(which):
    time.sleep(1)  # it ignores clicks at first
    chrome(f"document.querySelector('#ask [data-answer={which}]').click()")


def said():
    return run(tab(SITE), "said")


def permissions():
    go(SITE + "/")
    until(lambda: tab(SITE) and run(tab(SITE), "document.title") == "test")
    check("a page loads", any(r["path"] == "/" for r in seen))
    run(tab(SITE), "place()")
    q = until(asked)
    check("a site has to ask for the location", q == SITE + " wants to know your location", q)
    answer("block")
    check("blocking refuses it", until(lambda: said() == "place no 1"), said())
    check("and the question goes away", until(lambda: not asked()))
    run(tab(SITE), "said='';place()")
    check("it can't ask again", until(lambda: said() == "place no 1") and not asked())
    run(tab(SITE), "void paste()")
    q = until(asked)
    check("and for the clipboard", q == SITE + " wants to read what you've copied", q)
    answer("block")
    check("which can be refused too", until(lambda: said() == "paste NotAllowedError"), said())


def requests():
    command("main:requests")
    side = ui("sidebar")
    run(tab(SITE), "location.reload()")
    time.sleep(2)
    run(tab(SITE), "post()")
    row = "[...document.querySelectorAll('.rq')].find(r=>r.textContent.includes('POST'))"
    check("the request log fills up", until(lambda: run(side, f"!!{row}")), run(side, "document.body.innerText"))
    run(side, f"{row}.click()")
    check("it shows what was sent", until(lambda: '{"a":1}' in run(side, "document.querySelector('.rqd').textContent")), run(side, "document.body.innerText"))
    run(side, "document.querySelector('[data-copy=\"0\"]').click()")
    time.sleep(1)
    curl = clipboard().replace("\r", "")
    check("it copies as curl", curl.startswith(f"curl '{SITE}/api?x=1'") and "sid=" not in curl, curl)
    run(side, "document.querySelector('[data-copy=\"1\"]').click()")
    time.sleep(1)
    curl = clipboard().replace("\r", "")
    check("with cookies if asked", "sid=" in curl, curl)
    before = len(seen)
    subprocess.run([r"C:\Program Files\Git\bin\bash.exe", "-c", curl], capture_output=True, timeout=30)
    r = seen[-1] if len(seen) > before else {}
    check("and the command does the same thing", (r.get("method"), r.get("body"), r.get("test")) == ("POST", '{"a":1}', "it's") and "sid=" in r.get("cookie", ""), f"{r} {curl}")


def recon():
    command("main:recon")
    side = ui("sidebar")
    text = lambda: run(side, "document.getElementById('content').textContent")
    check("recon reads the headers", until(lambda: "PHP/7.4.3" in text() and "No Content-Security-Policy" in text()), text())
    check("and the cookies", "HttpOnly" in text() and "page" in text(), text())
    go("https://example.com/")
    check("and the certificate", until(lambda: "Certificate" in text() and "days left" in text() and "example.com" in text(), 30), text())
    go(SITE + "/")
    until(lambda: tab(SITE))


def sessions():
    normal = until(lambda: run(tab(SITE, False), "document.cookie"))
    before = len(seen)
    tab_id = chrome("document.querySelector('.tab.active').dataset.id")
    command(f"tab:isolate:{tab_id}")
    until(lambda: tab(SITE, True) and run(tab(SITE, True), "document.title") == "test", 30)
    own = run(tab(SITE, True), "document.cookie") if tab(SITE, True) else None
    check("an isolated tab opens", own is not None, str(until.__dict__))
    check("with its own cookies", own and own != normal, f"{own} {normal}")
    # The toolbar fetches the site's icon with everyday cookies, so look at the page itself.
    first = next((r["cookie"] for r in seen[before:] if r["path"] == "/"), "never opened")
    check("and starts signed out", first == "", first)


def proxy():
    threading.Thread(target=(fwd := http.server.ThreadingHTTPServer(("127.0.0.1", 8080), Forward)).serve_forever, daemon=True).start()
    before = len(seen)
    chrome("send({cmd:'proxy'})")
    check("turning the proxy on sends the isolated tab through it", until(lambda: any("8099" in p for p in through), 40), str(through))
    check("it comes back by itself, still signed in", until(lambda: "sid=" in seen[-1]["cookie"] and len(seen) > before), str(seen[before:]))
    go("https://secret.example/")
    check("it accepts a certificate from a proxy on this computer", until(lambda: run(tab("https://secret.example", True), "document.title") == "opened by us"), str(through[-5:]))
    n = len(through)
    # The everyday tab carries on without it.
    run(tab(SITE, False), "fetch('/api?everyday')")
    time.sleep(2)
    check("everyday tabs don't use it", not any("everyday" in p for p in through[n:]) and any("everyday" in r["path"] for r in seen))
    fwd.shutdown()
    fwd.server_close()
    before = len(seen)
    go(SITE + "/direct")
    time.sleep(5)
    check("with the proxy gone, nothing goes direct", not any(r["path"] == "/direct" for r in seen[before:]), str(seen[before:]))
    chrome("send({cmd:'proxy'})")
    check("turning it off connects directly again", until(lambda: any(r["path"] == "/direct" for r in seen[before:]), 40), str(seen[before:]))


def setting(**changes):
    """Change settings like the Settings page does. Some restart the browser process, so wait."""
    old = ui("chrome")["id"] if "third_party_cookies" in changes else None
    go("jumpbox://settings")
    time.sleep(1)
    js = "".join(f"(e=>{{e.type==='checkbox'?e.checked={json.dumps(v)}:e.value={json.dumps(str(int(v)))};e.dispatchEvent(new Event('change',{{bubbles:true}}))}})(document.querySelector({json.dumps('#pscope' if k == 'proxy_all_tabs' else f'[data-key={k}]')}));" for k, v in changes.items()) + "true"
    until(lambda: run(ui("settings"), js))  # again if the page was still loading
    time.sleep(2)
    if old:
        check("the browser comes back after a restart of its engine", until(lambda: ui("chrome") and ui("chrome")["id"] != old and ui("settings"), 40), str(changes))


def third(n):
    """Does another site's cookie come back when it's used inside our page?"""
    # Set it as that site itself first, so only sending it is in question.
    go(f"http://localhost:8099/third?own{n}")
    until(lambda: any(r["path"] == f"/third?own{n}" for r in seen))
    go(f"{SITE}/holds{n}")
    until(lambda: run(tab(f"{SITE}/holds{n}", False), "document.title") == "test")
    js = f"fetch('http://localhost:8099/third?{n}',{{mode:'no-cors',credentials:'include'}})"
    for _ in range(2):
        until(lambda: run(tab(f"{SITE}/holds{n}", False), js + ".then(()=>1)"))
    got = [r["cookie"] for r in seen if r["path"].startswith("/third") and r["path"].endswith(str(n))]
    print("   other site was sent:", got)
    return "third=1" in got[-1]


def everywhere():
    fwd = http.server.ThreadingHTTPServer(("127.0.0.1", 8080), Forward)
    threading.Thread(target=fwd.serve_forever, daemon=True).start()
    setting(proxy_all_tabs=True)
    chrome("send({cmd:'proxy'})")
    time.sleep(6)
    through.clear()
    go(SITE + "/all")
    check("every tab can go through the proxy", until(lambda: any("/all" in p for p in through), 40), str(through))
    fwd.shutdown()
    fwd.server_close()
    before = len(seen)
    go(SITE + "/all2")
    time.sleep(5)
    check("and none of them go direct when it's gone", not any(r["path"] == "/all2" for r in seen[before:]))
    chrome("send({cmd:'proxy'})")
    check("and back", until(lambda: any(r["path"] == "/all2" for r in seen[before:]), 40), str(seen[before:]))


def security():
    check("another site's cookies work normally", third(1))
    setting(third_party_cookies=False)
    check("and not when they're turned off", not third(2))
    setting(third_party_cookies=True)
    subprocess.run("net stop http /y", shell=True, capture_output=True)  # Windows keeps port 80 for itself
    plain = []

    class Plain(Site):
        def do_GET(self):
            plain.append((self.headers.get("Host"), self.path))
            super().do_GET()

    threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 80), Plain).serve_forever, daemon=True).start()
    with open(r"C:\Windows\System32\drivers\etc\hosts", "a") as f:
        f.write("\n127.0.0.1 plain-site.com other-plain.com\n")
    setting(https_only=True)
    go("http://example.com/")
    check("HTTPS-only uses https instead", until(lambda: tab("https://example.com/", False), 30))
    go("http://plain-site.com/")
    page = ui("insecure")
    check("and warns when it can't", page is not None and until(lambda: "plain-site.com" in run(page, "document.body.innerText")))
    check("without sending anything", not plain, str(plain))
    go(SITE + "/port")
    check("addresses with a port are left alone", until(lambda: tab(SITE + "/port", False)))
    go("http://plain-site.com/")
    page = ui("insecure")
    time.sleep(1)
    run(page, "document.getElementById('go').click()")
    check("it can be opened anyway", until(lambda: tab("http://plain-site.com/", False)), str(plain))
    until(lambda: run(tab("http://plain-site.com/", False), "new Image().src='http://other-plain.com/pic.png'"))
    time.sleep(3)
    check("but not other sites' files on it", not any("other-plain" in h for h, _ in plain), str(plain))
    setting(https_only=False)


def clipboard():
    return subprocess.run(["powershell", "-command", "Get-Clipboard -Raw"], capture_output=True, text=True).stdout.strip()


def passwords():
    secret, master, file = "Sesame-0pen!", "correct horse battery", DATA / "passwords.json"
    form = lambda site=SITE: until(lambda: (p := tab(site + "/login", False)) and run(p, "document.title") == "sign in" and p)
    boxes = lambda p: run(p, "[...document.querySelectorAll('input')].map(e=>e.value).join('|')")
    row = lambda: chrome("document.body.classList.contains('pw') ? document.getElementById('pwt').textContent : ''")
    key = lambda: chrome("(b=>b.hidden ? 'none' : b.classList.contains('has') ? 'saved' : 'empty')(document.getElementById('pwfill'))")

    def sign_in(user, password):
        go(SITE + "/login")
        p = form()
        types(p, "[name=user]", user)
        types(p, "[name=pass]", password)
        run(p, "document.querySelector('button').click()")

    def press(which):
        time.sleep(1)
        chrome(f"document.querySelector('#pw [data-answer={which}]').click()")

    sign_in("jo", secret)
    check("it offers to save a login", until(lambda: row() == "Save this login for http://127.0.0.1:8099 (jo)?"), row())
    check("and writes nothing before you say so", not file.exists())
    press("save")
    saved = until(lambda: file.exists() and json.loads(file.read_text()))
    check("saving makes a file only this account can open", saved and saved["lock"] == "system" and saved["key"] and secret not in file.read_text(), str(saved)[:200])
    go(SITE + "/login")
    p = form()
    check("the key lights up", until(lambda: key() == "saved"), key())
    check("nothing is filled by itself", boxes(p) == "|", boxes(p))
    chrome("document.getElementById('pwfill').click()")
    check("clicking it fills the form", until(lambda: boxes(p) == f"jo|{secret}"), f"{boxes(p)} {row()}")
    go("http://localhost:8099/login")
    p = form("http://localhost:8099")
    time.sleep(1.5)
    check("another site gets nothing", key() == "empty" and boxes(p) == "|", f"{key()} {boxes(p)}")
    # What a page could send if it wanted to.
    for m in ("pw_state", "pw_show", "pw_start_over", "pw_unmaster"):
        run(p, f"window.jumpbox={{onData:d=>window.got=d,onPassword:d=>window.got=d}};window.ipc.postMessage(JSON.stringify({{cmd:'{m}',id:1,token:'x'}}))")
    time.sleep(1)
    check("a page can't ask for passwords", run(p, "typeof got") == "undefined" and file.exists())
    # The request log.
    command("main:requests")
    side = ui("sidebar")
    sign_in("jo", secret)
    line = "[...document.querySelectorAll('.rq')].find(r=>r.textContent.includes('POST'))"
    until(lambda: run(side, f"!!{line}"))
    run(side, f"{line}.click()")
    shown = until(lambda: "(hidden)" in run(side, "document.querySelector('.rqd').textContent"))
    check("the request log hides it", shown and secret not in run(side, "document.body.textContent"), run(side, "document.querySelector('.rqd').textContent"))
    check("nothing is offered for what's already saved", not row(), row())
    sign_in("jo", secret + "2")
    check("a new password is offered as an update", until(lambda: row().startswith("Update")), row())
    press("save")
    # The Passwords page.
    command("main:passwords")
    p = ui("passwords")
    text = lambda: run(p, "document.body.innerText")
    check("the Passwords page lists it", until(lambda: "127.0.0.1:8099" in text() and "jo" in text()) and secret not in text(), text())
    press_page = lambda t: run(p, f"[...document.querySelectorAll('button')].find(b=>(b.title||b.textContent).startsWith({json.dumps(t)})).click()")
    press_page("Show password")
    check("and shows it when asked", until(lambda: secret + "2" in text()), text())
    press_page("Copy password")
    check("and copies it", until(lambda: clipboard() == secret + "2"), clipboard())
    time.sleep(47)
    check("which comes off the clipboard again", clipboard() == "", clipboard())
    press_page("Set")
    types(p, "#d-new", master)
    types(p, "#d-again", master)
    run(p, "document.querySelector('form').requestSubmit()")
    check("a master password can be set", until(lambda: json.loads(file.read_text())["lock"] == "password"), text())
    press_page("Lock")
    check("and locks it", until(lambda: "Unlock" in text()) and "jo" not in text(), text())
    types(p, "#master", "not this one")
    run(p, "document.querySelector('form').requestSubmit()")
    check("the wrong one doesn't open it", until(lambda: "isn't right" in text()), text())
    go(SITE + "/login")
    f = form()
    until(lambda: key() != "none")
    chrome("document.getElementById('pwfill').click()")
    check("filling asks for it", until(lambda: row() == "Your passwords are locked"), row())
    types(ui("chrome"), "#pwq", master)
    chrome("document.querySelector('#pw [data-answer=unlock]').click()")
    check("and then fills", until(lambda: boxes(f) == f"jo|{secret}2"), f"{boxes(f)} {row()}")
    command("main:passwords")
    p = ui("passwords")
    until(lambda: "Turn off" in text())
    press_page("Turn off")
    types(p, "#d-cur", master)
    run(p, "document.querySelector('form').requestSubmit()")
    check("it can be handed back to Windows", until(lambda: json.loads(file.read_text())["lock"] == "system"), text())
    time.sleep(3)
    found = []
    for x in DATA.rglob("*"):
        try:
            b = x.read_bytes() if x.is_file() else b""
        except OSError:
            continue  # the engine is using it
        if any(s.encode(e) in b for s in (secret, master) for e in ("utf-8", "utf-16le")):
            found.append(str(x.relative_to(DATA)))
    check("neither is anywhere on disk", not found, str(found))
    for _ in range(2):  # the two tabs opened along the way
        chrome("send({cmd:'key',k:'C-w'})")
        time.sleep(1)
    go(SITE + "/")
    until(lambda: tab(SITE + "/"))


def closing():
    folder = DATA / "sessions"
    check("the session has its own folder", folder.is_dir() and any(folder.iterdir()))
    chrome("send({cmd:'key',k:'C-w'})")
    check("closing its last tab deletes it", until(lambda: not any(folder.iterdir()), 40), str(list(folder.iterdir())))


def explain():
    """What the machine looked like when it went wrong."""
    print("-- what it said:", open("app.log", errors="replace").read()[-3000:])
    print("-- profile:", *[str(f.relative_to(DATA)) for f in DATA.rglob("*") if len(f.relative_to(DATA).parts) < 4][:60], sep="\n   ")
    print("-- ports:", [(str(f), f.read_text().split()[:1]) for f in DATA.rglob("DevToolsActivePort")])
    q = "Get-CimInstance Win32_Process -Filter \"name='msedgewebview2.exe'\" | Where-Object {$_.CommandLine -notlike '*--type=*'} | ForEach-Object {$_.CommandLine}"
    print("-- engine:", subprocess.run(["powershell", "-command", q], capture_output=True, text=True).stdout[:6000])
    print("-- pages:", [(p["type"], p["url"]) for p in pages()], flush=True)


def main():
    subprocess.run([r"C:\Program Files\Git\usr\bin\openssl.exe", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "30", "-subj", "/CN=not trusted", "-keyout", "k.pem", "-out", "c.pem"], check=True, capture_output=True)
    threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 8099), Site).serve_forever, daemon=True).start()
    app = subprocess.Popen([sys.argv[1]], env={**os.environ, "JUMPBOX_ENGINE_ARGS": "--remote-debugging-port=0"}, stdout=open("app.log", "w"), stderr=subprocess.STDOUT)
    try:
        check("Jumpbox starts", until(lambda: chrome("typeof send") == "function" and ui("newtab"), 40))
        if failed:
            explain()
            sys.exit(1)
        for part in (permissions, passwords, requests, recon, sessions, proxy, closing, everywhere, security):
            print("--", part.__name__, flush=True)
            try:
                part()
            except Exception as e:
                check(f"{part.__name__} runs to the end", False, repr(e))
        if failed:
            explain()
        check("Jumpbox is still running", app.poll() is None, str(app.poll()))
    finally:
        app.kill()
    print("\n" + (f"{len(failed)} failed: " + "; ".join(failed) if failed else "all good"))
    sys.exit(bool(failed))


main()
