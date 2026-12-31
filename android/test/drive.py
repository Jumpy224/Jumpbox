#!/usr/bin/env python3
"""Uses the app in an emulator like a person would, against a local test site.

    drive.py <apk> <folder from update-files.sh>
    drive.py <apk> --quick --part=1      (an emulator must be running; exits 1 if a check fails)

Small screenshots go into the output as base64 so a run can be looked at afterwards.
"""
import base64
import http.client
import http.server
import re
import ssl
import subprocess
import sys
import threading
import time
import urllib.parse
import xml.etree.ElementTree as ET

PKG = "io.github.jumpy224.jumpbox.test"
SITE = "http://10.0.2.2:8099"
PART = next((a[7:] for a in sys.argv if a.startswith("--part=")), "all")  # to share the work between phones
QUICK = "--quick" in sys.argv  # the everyday checks only: see .github/workflows/android.yml
reports, requests, posted, failed, agents, hints, missed = [], [], [], [], [], [], []

PAGE = """<!doctype html><meta name=viewport content="width=device-width"><title>%s</title>
<style>%s</style><h1>%s</h1><p><a id=a href="/second">Second page</a></p>
<p><a target=_blank href="/popup">New window link</a></p><p><a href="mailto:a@b.example">Mail link</a></p>
<p><a href="/file.bin" download>Download link</a></p><div id=box class="AdContainer">ad</div>
<script src="https://securepubads.g.doubleclick.net/tag/js/gpt.js" onerror="ad='blocked'" onload="ad='loaded'"></script>
<script>const seen=document.cookie;document.cookie='seen=1;max-age=9999;path=/';
setTimeout(()=>fetch('/report?'+new URLSearchParams({page:location.pathname,ad:window.ad||'?',cookie:seen,
dark:matchMedia('(prefers-color-scheme: dark)').matches,agent:navigator.userAgent,popup:!!window.opener,box:document.getElementById('box').offsetHeight})),500)</script>"""


LOGIN = b"""<!doctype html><title>sign in</title><meta name=viewport content="width=device-width"><h1>Sign in</h1>
<form method=post action=/in><input name=user aria-label="user box" autofocus><p><input name=pass type=password aria-label="pass box"></p><button>Go</button></form>
<script>let l;setInterval(()=>{const v=[...document.querySelectorAll('input')].map(e=>e.value).join('|');
if(v!==l){l=v;fetch('/report?'+new URLSearchParams({page:'/login',host:location.host,v}))}},150)</script>"""


class Site(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        posted.append(self.rfile.read(int(self.headers.get("Content-Length", 0))).decode())
        body = b"<title>in</title><h1>welcome</h1>"
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        requests.append(self.path)
        url = urllib.parse.urlparse(self.path)
        kind, extra = "text/html", []
        if url.path == "/report":
            reports.append(dict(urllib.parse.parse_qsl(url.query)))
            body = b""
        elif url.path == "/file.bin":
            body, kind = b"x" * 5000, "application/octet-stream"
            extra = [("Content-Disposition", 'attachment; filename="test file.bin"')]
        elif url.path == "/login":
            body = LOGIN
        elif url.path == "/recon":
            extra = [("Set-Cookie", "PHPSESSID=secretvalue; Path=/"), ("X-Powered-By", "PHP/7.4.3")]
            body = b"""<title>shop</title><meta name=viewport content="width=device-width"><h1>Shop</h1><!-- TODO remove /old-admin -->
<form action="/login"><input name=user><input type=password name=pass></form>
<form method=post action="/x"><input name="<img src=x onerror=document.title='XSS'>"></form><script>fetch('/report?page=/recon')</script>"""
        elif url.path == "/m" and "Mobile" not in self.headers.get("User-Agent", ""):
            # A phone address that sends computers elsewhere. That place never sends phones back.
            self.send_response(302)
            self.send_header("Location", "http://localhost:8099/www")
            self.end_headers()
            return
        elif url.path in ("/m", "/m2", "/www", "/www2"):
            body = f"<title>at {url.path}</title><h1>at {url.path}</h1><script>fetch('/report?host='+location.hostname+'&page={url.path}')</script>".encode()
        elif url.path in ("/sticky", "/fresh"):
            # Like many sites: a different page for phones, chosen by the browser's name.
            # /sticky also says "nothing changed" whenever asked, whoever is asking.
            mobile = "Mobile" in self.headers.get("User-Agent", "")
            agents.append((url.path, mobile, self.headers.get("Sec-CH-UA-Mobile")))
            if url.path == "/sticky":
                extra = [("ETag", '"same"'), ("Cache-Control", "max-age=600")]
                if self.headers.get("If-None-Match"):
                    self.send_response(304)
                    self.end_headers()
                    return
            kind_ = "phone" if mobile else "computer"
            body = (("<meta name=viewport content='width=device-width'>" if mobile else "")
                    + f"<title>{kind_}</title><h1>{kind_} version</h1><div style='width:{300 if mobile else 1100}px'>x</div><script>setTimeout(()=>"
                    + "fetch('/report?'+new URLSearchParams({page:location.pathname,kind:document.title,"
                    + "width:innerWidth,scale:visualViewport.scale})),800)</script>").encode()
        elif url.path == "/ask":
            body = b"""<title>ask</title><meta name=viewport content="width=device-width"><h1>ask</h1>
<p><button id=c>take a picture</button></p><p><button id=g>find me</button></p><script>
const say=r=>fetch('/report?page=/ask&said='+encodeURIComponent(r));say('open');
c.onclick=()=>navigator.mediaDevices.getUserMedia({video:true}).then(()=>say('camera ok'),e=>say('camera '+e.name));
g.onclick=()=>navigator.geolocation.getCurrentPosition(()=>say('place ok'),e=>say('place no '+e.code),{timeout:9000});</script>"""
        elif url.path == "/auth" and not self.headers.get("Authorization"):
            self.send_response(401)
            self.send_header("WWW-Authenticate", 'Basic realm="x"')
            self.end_headers()
            return
        else:
            if url.path == "/slow":
                time.sleep(1.5)
            dark = "body{background:#111;color:#eee}a{color:#8cf}h1{font-size:30px}p{margin:22px 0}"
            name = url.path.strip("/") or "first"
            body = (PAGE % (name + " title", "" if url.path == "/bare" else dark, name)).encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        for h in extra:
            self.send_header(*h)
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


class Secure(Site):
    def do_GET(self):
        body = b"<title>secure</title><h1>over https</h1>"
        hints.append((self.headers.get("Sec-CH-UA-Mobile"), self.headers.get("Sec-CH-UA-Platform"), self.headers.get("Sec-CH-UA")))
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def adb(*a, binary=False):
    out = subprocess.run(["adb", *a], capture_output=True, timeout=120).stdout
    return out if binary else out.decode(errors="replace")


def sh(cmd):
    return adb("shell", cmd)


def nodes():
    for _ in range(4):
        x = adb("exec-out", "uiautomator dump /dev/tty")
        m = re.search(r"<\?xml.*</hierarchy>", x, re.S)
        if m:
            out = []
            for n in ET.fromstring(m[0]).iter("node"):
                b = list(map(int, re.findall(r"\d+", n.get("bounds"))))
                out.append((n.get("text") or "", n.get("content-desc") or "", b))
            return out
        time.sleep(1)
    return []


def find(label, exact=True, top=False):
    """[top]: the card in the tab list. Some Androids still list the page that's behind it."""
    now = list(nodes())
    if top:
        now = [n for i, n in enumerate(now) if any(f"Close {label}" in x[:2] for x in now[i + 1:i + 3])]
    for text, desc, b in now:
        if b[2] > b[0] and b[3] > b[1] and any(label == s or (not exact and label.lower() in s.lower()) for s in (text, desc)):
            return ((b[0] + b[2]) // 2, (b[1] + b[3]) // 2)


def tap(label, exact=True, wait=.7, long=False, top=False):
    at = None
    for _ in range(5):
        at = find(label, exact, top)
        if at:
            break
        time.sleep(1)
    if not at:
        check(f"'{label}' is on screen", False)
        print("   on screen:", [t or d for t, d, _ in nodes() if t or d][:60])
        shot("missing")
        missed.append(label)
        if len(missed) == 3:
            # Lost: the rest would only fail too. Say what Android was doing.
            print(sh("logcat -d -s ActivityTaskManager ActivityManager AndroidRuntime DEBUG | tail -60"))
            print("giving up: 3 things weren't where they should be")
            sys.exit(1)
        return False
    sh(f"input swipe {at[0]} {at[1]} {at[0]} {at[1]} 900" if long else f"input tap {at[0]} {at[1]}")
    time.sleep(wait)
    return True


def visible(label, exact=False):
    return find(label, exact) is not None


def sees(label, exact=False, within=10):
    """Wait for something to show up, and no longer than it takes."""
    end = time.time() + within
    while True:
        if find(label, exact):
            return True
        if time.time() > end:
            return False


def until(done, within=15):
    end = time.time() + within
    while not done() and time.time() < end:
        time.sleep(.1)


def go(address, wait=4):
    reports_back = wait and address.startswith(SITE + "/") and not address.endswith("/auth")
    for _ in range(3):
        tap("Address bar", wait=.8)
        sh("input text '" + address.replace(" ", "%s") + "'")
        before = len(reports)
        sh("input keyevent ENTER")
        if not reports_back:
            time.sleep(wait)
            return
        until(lambda: len(reports) > before, 10)
        # Slow emulators sometimes repeat a key, and then this isn't where we wanted to go.
        if len(reports) > before or address[len(SITE):] in requests or visible("Private tabs need"):
            return
        print("   never got to", address)


def back(wait=.7):
    sh("input keyevent BACK")
    time.sleep(wait)


def check(what, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + what + (f"   {detail}" if detail and not ok else ""), flush=True)
    if not ok:
        failed.append(what)


def shot(name):
    png = adb("exec-out", "screencap -p", binary=True)
    jpg = subprocess.run(["convert", "png:-", "-resize", "300x", "-quality", "45", "jpg:-"], input=png, capture_output=True).stdout
    print(f"@@shot {name} {base64.b64encode(jpg).decode()}", flush=True)


def hidden_shot(name):
    """What's kept out of screenshots can still be seen on the emulator's own window."""
    subprocess.run("rm -rf /tmp/hidden; mkdir /tmp/hidden", shell=True)
    adb("emu", "screenrecord", "screenshot", "/tmp/hidden")
    png = subprocess.run("cat /tmp/hidden/*.png", shell=True, capture_output=True).stdout
    if png:
        jpg = subprocess.run(["convert", "png:-", "-resize", "300x", "-quality", "45", "jpg:-"], input=png, capture_output=True).stdout
        print(f"@@shot {name} {base64.b64encode(jpg).decode()}", flush=True)


def flash(what, action, seconds=6):
    """Record the screen during `action` and count frames that are mostly white."""
    rec = subprocess.Popen(["adb", "shell", f"screenrecord --time-limit {seconds} /sdcard/r.mp4"])
    time.sleep(1.5)
    action()
    rec.wait()
    time.sleep(1)
    adb("pull", "/sdcard/r.mp4", "/tmp/r.mp4")
    raw = subprocess.run(["ffmpeg", "-loglevel", "error", "-i", "/tmp/r.mp4", "-vf", "crop=iw:ih/2:0:0,scale=40:80,format=gray", "-f", "rawvideo", "-"], capture_output=True).stdout
    frames = [raw[i:i + 3200] for i in range(0, len(raw) - 3199, 3200)]
    # The top half: below that is the keyboard, which has its own colours.
    white = [i for i, f in enumerate(frames) if sum(p > 200 for p in f) > 3200 * .3]
    check(f"no white flash: {what}", len(frames) > 3 and not white, f"{len(white)} of {len(frames)} frames, at {white[:8]}")


def last(path):
    return next((r for r in reversed(reports) if r["page"] == path), {})


def private():
    """In a private tab that has just opened /private1."""
    check("private tabs start without cookies", last("/private1") and "cookie" not in last("/private1"), str(last("/private1")))
    go(SITE + "/private2")
    check("and keep their own while open", "seen=1" in last("/private2").get("cookie", ""), str(last("/private2")))
    tap("Tabs", wait=2)
    tap("Close private2 title", wait=2)
    back()
    tap("Menu")
    tap("New private tab", wait=2)
    go(SITE + "/private3")
    check("closing private tabs erases them", last("/private3") and "cookie" not in last("/private3"), str(last("/private3")))
    tap("Tabs", wait=2)
    tap("Close private3 title", wait=2)
    back()
    tap("Menu")
    tap("History")
    check("private pages stay out of history", not visible("private1") and not visible("private3"))
    back()


def desktop_site(path, rounds):
    """Turning "Desktop site" on and off again must end up where it started, every time."""
    def wait():
        start = time.time()
        while time.time() - start < 30:
            if last(path):
                return dict(last(path), took=round(time.time() - start, 1))
            time.sleep(.2)
        return {}

    def switch():
        tap("Menu")
        reports.clear()
        agents.clear()
        tap("Desktop site", wait=0)
        return wait()

    reports.clear()
    go(SITE + path)
    first = wait()
    results = []
    for _ in range(rounds):
        on = switch()
        off = switch()
        results.append((on.get("kind"), on.get("took"), off.get("kind"), off.get("took"), agents[:]))
        if not off:
            shot("desktop-stuck")
            print(adb("logcat", "-d", "-t", "150"))
        same = off.get("width") == first.get("width") and off.get("scale") == first.get("scale")
        if on.get("kind") != "computer" or off.get("kind") != "phone" or not same:
            break
    print("  ", path, results)
    check(f"desktop site turns on ({path})", on.get("kind") == "computer", str(on))
    check(f"desktop site turns off ({path})", off.get("kind") == "phone", str(off))
    check(f"and the page is phone-sized again ({path})", same, f"{first} {off}")


def bottom_bar(style):
    """The menu's last line must be clear of the navigation bar."""
    if style:
        sh(f"cmd overlay enable-exclusive --category com.android.internal.systemui.navbar.{style}")
        time.sleep(4)
    height = int(re.findall(r"x(\d+)", sh("wm size"))[-1])
    density = int(re.findall(r"(\d+)", sh("wm density"))[-1])
    bar = (24 if style == "gestural" or QUICK else 48) * density // 160
    tap("Menu")
    shot(f"menu-{style or 'default'}")
    ends = [b[3] for t, _, b in nodes() if t == "Settings"]
    check(f"the menu clears the navigation bar ({style or 'default'})", ends and ends[0] <= height - bar, f"{ends} of {height}, bar {bar}")
    tap("Settings")
    check("and Settings opens from it", sees("Search engine"))
    back()


class Forward(http.server.BaseHTTPRequestHandler):
    """A small proxy, standing in for Burp. Keeps a list of what came through it."""
    seen = []

    def do_GET(self):
        Forward.seen.append(self.path)
        url = urllib.parse.urlparse(self.path)
        if url.port != 8099:  # only the test site
            return self.send_error(502)
        c = http.client.HTTPConnection("127.0.0.1", 8099)
        c.request("GET", url.path + ("?" + url.query if url.query else ""), headers={k: v for k, v in self.headers.items() if k.lower() != "proxy-connection"})
        r = c.getresponse()
        body = r.read()
        self.send_response(r.status)
        for k, v in r.getheaders():
            if k.lower() not in ("connection", "transfer-encoding"):
                self.send_header(k, v)
        self.end_headers()
        self.wfile.write(body)

    def do_CONNECT(self):
        Forward.seen.append(self.path)
        self.send_error(502)

    def log_message(self, *a):
        pass


def scroll_to(label, tries=6):
    for _ in range(tries):
        if visible(label, True):
            return True
        sh("input swipe 500 1500 500 700 300")
        time.sleep(.6)
    return False


def tools(old):
    """Part 3: tab groups, recon and the proxy."""
    # --- groups
    go(SITE + "/one")
    for page in ("/two", "/three"):
        tap("Menu")
        tap("New tab", wait=1)
        go(SITE + page)
    tap("Tabs", wait=1.5)
    check("it says how to make a group", sees("Hold a tab"))
    tap("one title", long=True, top=True)
    tap("New group…")
    sh("input text Work")
    tap("Save", wait=1.5)
    check("a tab can start a group", sees("Group Work", True) and sees("1 tab", True))
    tap("three title", long=True, top=True)
    tap("Move to Work", wait=1.5)
    shot("groups")
    order = [d for _, d, _ in nodes() if d in ("one title", "two title", "three title", "Group Work")]
    check("a tab can join it, and they sit together", order[order.index("Group Work"):][1:3] == ["one title", "three title"], str(order))
    tap("Group Work")
    check("a group folds away", not visible("one title", True) and sees("two title", True))
    shot("groups-folded")
    tap("Options for Work")
    shot("group-menu")
    tap("Rename group")
    sh("input text Lab")
    tap("Save", wait=1.5)
    check("a group can be renamed", sees("Group Lab", True))
    back()
    sh("input keyevent HOME")
    time.sleep(2)
    sh(f"am force-stop {PKG}")
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(4)
    tap("Tabs", wait=1.5)
    check("groups survive a restart, still folded", sees("Group Lab", True) and not visible("one title", True))
    tap("Group Lab")
    tap("one title", wait=3, top=True)
    tap("Second page", long=True)
    tap("Open in new tab", wait=3)
    tap("Tabs", wait=1.5)
    check("links from a grouped tab join its group", sees("3 tabs", True))
    tap("Options for Lab")
    tap("Close group")
    tap("Close", wait=2)
    tap("Tabs", wait=1.5)
    check("a group closes together", sees("two title", True) and not visible("one title", True) and not visible("Group Lab", True))
    back()

    # --- recon
    go(SITE + "/recon")
    before = requests.count("/recon")
    tap("Menu")
    tap("Recon", wait=2)
    shot("recon")
    check("recon finds a password sent in the address", sees("Password in the address"))
    check("without calling headers missing it hasn't seen", not visible("No Content-Security-Policy"))
    check("and without asking the site for anything", requests.count("/recon") == before)
    tap("Get headers", wait=2)
    check("headers can be asked for", sees("No Content-Security-Policy") and requests.count("/recon") == before + 1)
    if not old:
        check("cookies are checked", scroll_to("Session cookie not locked down"))
    shot("recon-headers")
    check("nothing on the page became anything but text", not visible("XSS", True))
    back()

    asking()

    # --- proxy
    threading.Thread(target=(forward := http.server.ThreadingHTTPServer(("0.0.0.0", 8088), Forward)).serve_forever, daemon=True).start()
    tap("Menu")
    tap("Proxy", wait=1)
    if visible("The proxy needs a newer WebView"):
        print("   this WebView is too old for the proxy")
        back()
        return
    tap("Address")
    sh("input text nonsense")
    tap("Save", wait=1)
    check("a bad proxy address isn't taken", sees("127.0.0.1:8080", True))
    tap("Address")
    sh("input text 10.0.2.2:8088")
    tap("Save", wait=1)
    shot("proxy")
    tap("Send every tab through the proxy", wait=4)
    Forward.seen.clear()
    go(SITE + "/through")
    shot("proxy-on")
    check("pages go through the proxy", any("/through" in p for p in Forward.seen), str(Forward.seen))
    check("and it's obvious", sees("Address bar, proxy on", True))
    check("ads aren't blocked while testing", any("doubleclick" in p for p in Forward.seen), str(Forward.seen))
    sh(f"am force-stop {PKG}")
    Forward.seen.clear()
    seen = len(requests)
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(6)
    direct = len(requests[seen:]) - len([p for p in Forward.seen if ":8099" in p])
    check("a restart stays on the proxy", len(Forward.seen) > 0 and direct == 0, f"{requests[seen:]} {Forward.seen}")
    forward.shutdown()
    forward.server_close()
    seen = len(requests)
    go("10.0.2.2:8099/direct", 6)
    shot("proxy-down")
    check("with the proxy gone, nothing goes direct", "/direct" not in requests[seen:] and sees("The proxy is on"), str(requests[seen:]))
    tap("Menu")
    tap("Proxy", wait=1)
    tap("Send every tab through the proxy", wait=4)
    check("turning it off goes direct again", "/direct" in requests[seen:], str(requests[seen:]))
    tap("Menu")
    tap("History")
    check("proxied pages stay out of history", not visible("through title"))
    back()


def asking():
    """Camera and location: the site has to ask, then Android does."""
    adb("reverse", "tcp:8099", "tcp:8099")  # pages can only ask over https or from localhost
    said = lambda: last("/ask").get("said")
    go("localhost:8099/ask", 3)
    tap("find me", wait=1.5)
    shot("ask")
    check("a site has to ask for the location", sees("wants to know your location") and said() == "open", str(said()))
    back(1.5)
    check("dismissing refuses it once", (until(lambda: said() != "open", 5), said() == "place no 1")[1], str(said()))
    tap("take a picture", wait=1.5)
    check("and for the camera", sees("wants to use your camera"))
    tap("Block" if visible("Block", True) else "BLOCK", wait=2)
    check("blocking refuses it", said() == "camera NotAllowedError", str(said()))
    reports.clear()
    tap("take a picture", wait=2)
    check("and it can't ask again", said() == "camera NotAllowedError" and not visible("wants to use"), str(said()))
    tap("find me", wait=1.5)
    tap("Allow" if visible("Allow", True) else "ALLOW", wait=2.5)
    shot("ask-android")
    check("then Android asks for Jumpbox", "permissioncontroller" in sh("dumpsys window | grep mCurrentFocus") or "packageinstaller" in sh("dumpsys window | grep mCurrentFocus"))
    for w in ("While using the app", "Allow only while using the app", "Allow", "ALLOW"):
        if visible(w, True):
            tap(w, wait=2)
            break
    held = "ACCESS_FINE_LOCATION: granted=true" in sh(f"dumpsys package {PKG}") or "ACCESS_COARSE_LOCATION: granted=true" in sh(f"dumpsys package {PKG}")
    until(lambda: (said() or "").startswith("place"), 12)
    # Whether an emulator knows where it is doesn't matter, only that it wasn't refused.
    check("allowing it works", held and said() in ("place ok", "place no 2", "place no 3"), str(said()))
    tap("Menu")
    tap("Settings")
    check("the answers are in Settings", scroll_to("http://localhost:8099"))
    shot("ask-settings")
    back()


def passwords():
    """Saving and filling logins. Only over https or from the phone itself, hence localhost."""
    here, first, second, lock = "localhost:8099", "First-pw-1", "Second-pw-2", "Correct-horse-9"
    boxes = lambda: last("/login").get("v")
    file = lambda: sh(f"su 0 cat /data/data/{PKG}/files/passwords.json")
    secure = lambda: "SECURE" in "".join(re.findall(rf"{PKG}[\s\S]*?fl=([^\n]*)", sh("dumpsys window windows"))[:1])

    def page(site=here):
        reports.clear()
        go(site + "/login", 2)
        until(lambda: boxes() is not None, 8)
        check(f"the sign-in page at {site} opens empty", last("/login").get("host") == site and boxes() == "|", str(last("/login")))

    def sign_in(user, password, site=here):
        page(site)
        n = len(posted)
        sh(f"input text '{user}'")
        until(lambda: boxes() == f"{user}|", 5)  # or Tab overtakes the last letters
        sh("input keyevent TAB")
        sh(f"input text '{password}'")
        until(lambda: boxes() == f"{user}|{password}", 5)
        sh("input keyevent ENTER")
        until(lambda: len(posted) > n, 8)

    def screen():
        tap("Menu")
        tap("Passwords", wait=1.5)

    def press(label, wait=2):
        """Some Androids write their dialogs' buttons in capitals."""
        until(lambda: visible(label, True) or visible(label.upper(), True), 12)
        return tap(label if visible(label, True) else label.upper(), wait=wait)

    def write(box, text):
        tap(box, exact=False, wait=.5) if box else None
        sh("input keyevent MOVE_END")
        sh("input keyevent " + " ".join(["DEL"] * 24))
        sh(f"input text '{text}'")
        time.sleep(.8)

    if not visible("Address bar", True):
        back()
    adb("reverse", "tcp:8099", "tcp:8099")
    screen()
    shot("passwords-empty")
    check("the Passwords screen opens", sees("Nothing saved yet"))
    check("and stays out of screenshots", secure(), sh("dumpsys window windows | grep -m3 fl="))
    if visible("need a newer WebView"):
        print("   this WebView is too old to fill anything")
        back()
        return
    back()
    check("which are allowed again afterwards", not secure())

    sign_in("jo", first)
    check("it offers to save a login", sees("Save this login?") and sees("localhost:8099 · jo"))
    shot("offer")
    check("and writes nothing before you say so", "jumpbox_passwords" not in file())
    time.sleep(.8)
    tap("Save", wait=2)
    text = file()
    check("saving writes an encrypted file", '"lock": "system"' in text and first not in text and "localhost" not in text, text[:200])
    page()
    check("the key shows up", sees("Fill in your login", True))
    shot("key")
    check("nothing is filled in by itself", boxes() == "|", str(boxes()))
    tap("Fill in your login", wait=1.5)
    check("tapping it fills the form in", boxes() == f"jo|{first}", str(boxes()))

    # Everywhere else.
    page("127.0.0.1:8099")
    check("another site isn't offered it", sees("Passwords", True) and not visible("Fill in your login", True))
    tap("Passwords", wait=1.5)
    check("and is told so", sees("Nothing saved for"))
    back()
    page("10.0.2.2:8099")
    tap("Passwords", wait=1.5)
    check("a page without encryption gets nothing", sees("isn't encrypted") and boxes() == "|", str(boxes()))
    tap("OK")
    sign_in("jo", first, "10.0.2.2:8099")
    time.sleep(1.5)
    check("and nothing typed there is saved", not visible("Save this login?"))

    sign_in("jo", second)
    check("a new password is offered as an update", sees("Update this password?"))
    time.sleep(.8)
    tap("Update", wait=2)
    sign_in("ann", first)
    sees("Save this login?")
    time.sleep(.8)
    tap("Never for this site", wait=2)
    sign_in("ann", first)
    time.sleep(1.5)
    check("never means never", not visible("Save this login?"))

    # With a screen lock, showing one asks who you are.
    sh("locksettings set-pin 1234")
    screen()
    check("it's in the list, without the password", sees("jo", True) and not visible(second))
    hidden_shot("passwords")
    tap("http://localhost:8099", wait=1.5)
    tap("Show password", wait=3)
    check("showing it asks for the screen lock first", not visible(second) and re.search("onfirm|Biometric", sh("dumpsys window | grep mCurrentFocus")), sh("dumpsys window | grep mCurrentFocus"))
    sh("input text 1234")
    sh("input keyevent ENTER")
    check("and then shows the new one", sees(second, True))
    press("Close")
    tap("http://localhost:8099", wait=1.5)
    tap("Edit", wait=1.5)
    check("it can be edited", sees("Edit login"))
    press("Cancel")

    # Back up, delete, restore.
    scroll_to("Back up…")
    hidden_shot("passwords-end")
    tap("Back up…", wait=1.5)
    first_box, again = [i for i, n in enumerate(nodes()) if n[1] in ("Password for the backup", "Once more")][:2] or (0, 0)

    def write_at(i, text):
        b = nodes()[i][2]
        sh(f"input tap {(b[0] + b[2]) // 2} {(b[1] + b[3]) // 2}")
        time.sleep(.5)
        write(None, text)

    write_at(first_box, lock)
    write_at(again, "nope")
    press("Next")
    check("a backup password typed wrong is caught", sees("are different"))
    for _ in range(3):  # slow emulators mistype, and nobody can see it in these
        write_at(first_box, lock)
        write_at(again, lock)
        press("Next", wait=4)
        if not visible("are different"):
            break
    shot("backup")
    press("Save", wait=3)
    check("a backup is saved where you choose", sees("Backup saved"))
    press("OK")
    kept = sh("cat /sdcard/Download/jumpbox-passwords.backup")
    check("and is encrypted", '"lock": "password"' in kept and second not in kept and "localhost" not in kept, kept[:200])
    scroll_up()
    tap("http://localhost:8099", wait=1.5)
    tap("Delete", wait=1)
    press("Delete")
    check("a login can be deleted", sees("Nothing saved yet"))
    scroll_to("Restore a backup…")
    tap("Restore a backup…", wait=4)
    shot("restore")
    tap("jumpbox-passwords.backup", wait=3)
    sees("Password of the backup", True)
    write(None, "wrongwrong")
    press("Restore", wait=3)
    check("the wrong backup password is refused", sees("isn't right"))
    for _ in range(3):
        write(None, lock)
        press("Restore", wait=4)
        if not visible("isn't right"):
            break
    check("the right one brings it back", sees("Restored 1 login"))
    press("OK")
    sh("locksettings clear --old 1234")
    back()

    # The next day.
    sh("input keyevent HOME")
    time.sleep(1)
    sh(f"am force-stop {PKG}")
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(4)
    page()
    tap("Fill in your login", wait=2)
    check("it still fills after a restart", boxes() == f"jo|{second}", str(boxes()))

    tap("Menu")
    tap("New private tab", wait=2)
    if not visible("Private tabs need"):
        page()
        tap("Fill in your login", wait=2)
        check("private tabs can be filled", boxes() == f"jo|{second}", str(boxes()))
        sign_in("priv", "Private-pw-3")
        time.sleep(1.5)
        check("but nothing is saved from them", not visible("Save this login?"))
    tap("Menu")
    tap("New tab", wait=1.5)
    go("localhost:8099/kept?user=jo&password=in-the-address-4", 3)
    tap("Menu")
    tap("History")
    check("a password in an address stays out of history", sees("localhost:8099/kept") and not visible("in-the-address-4"))
    back()
    time.sleep(1.5)
    stored = sh(f"su 0 grep -rlE '{first}|{second}|{lock}|Private-pw-3|in-the-address-4' /data/data/{PKG}/files /data/data/{PKG}/shared_prefs")
    check("no password can be read from Jumpbox's files", not stored.strip(), stored)
    check("or the phone's log", not re.search(f"{first}|{second}|{lock}|Private-pw-3", adb("logcat", "-d")))


def scroll_up():
    for _ in range(3):
        sh("input swipe 500 700 500 1500 200")
    time.sleep(.6)


def updating(folder):
    """An old copy finds a newer release, refuses fakes, then installs the real one."""
    serve = {"tamper": None}

    class Releases(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            name = self.path.strip("/")
            if name not in ("update-android.json", "update-android.json.minisig", "jumpbox-android.apk"):
                return self.send_error(404)
            body = open(f"{folder}/{name}", "rb").read()
            if serve["tamper"] == name:
                body = body.replace(b"99.0.0", b"99.0.1") if name == "update-android.json" else body[:-1] + b"!"
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *a):
            pass

    threading.Thread(target=http.server.ThreadingHTTPServer(("0.0.0.0", 8098), Releases).serve_forever, daemon=True).start()
    version = lambda: "".join(re.findall(r"versionName=(\S+)", sh(f"dumpsys package {PKG}"))[:1])

    def settings_end():
        tap("Menu")
        tap("Settings")
        for _ in range(3):
            sh("input swipe 500 1500 500 400 300")
        time.sleep(1)

    adb("uninstall", PKG)
    print(adb("install", "-t", f"{folder}/0.0.1.apk").strip(), version())
    serve["tamper"] = "update-android.json"
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(5)
    check("a forged release isn't offered", not visible("is available"))
    go(SITE + "/kept", 3)
    tap("Menu")
    tap("Add bookmark")
    settings_end()
    tap("Check now", wait=4)
    shot("update-forged")
    check("and says why when asked", sees("isn't signed by the Jumpbox release key"))
    serve["tamper"] = "jumpbox-android.apk"
    tap("The update didn't work", wait=4)
    check("a genuine release is offered", sees("Jumpbox 99.0.0 is available"))
    sh(f"appops set {PKG} REQUEST_INSTALL_PACKAGES allow")
    tap("Jumpbox 99.0.0 is available", wait=8)
    check("a changed download is refused", sees("doesn't match the signed release") and version() == "0.0.1", version())
    serve["tamper"] = None
    # Newer Android closes the app whenever this permission changes, so start it again each time.
    start = f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity"
    sh(f"appops set {PKG} REQUEST_INSTALL_PACKAGES deny; sleep 2; am force-stop {PKG}; {start}")
    time.sleep(4)
    settings_end()
    tap("Check now", wait=4)
    tap("Jumpbox 99.0.0 is available", wait=2)
    shot("update-permission")
    check("it explains the permission it needs", sees("Let Jumpbox update itself"))
    tap("Continue", wait=3)
    shot("update-allow")
    check("and opens the right screen", sees("Allow from this source"))
    sh(f"appops set {PKG} REQUEST_INSTALL_PACKAGES allow; sleep 2; {start}")
    time.sleep(12)
    check("then carries on by itself", not visible("Tap to update"))
    shot("update-ask")
    if int(sh("getprop ro.build.version.sdk")) >= 31:
        until(lambda: version() == "99.0.0", 30)
        check("it installs without a second question", version() == "99.0.0", version())
    else:
        check("Android asks before installing", version() == "0.0.1" and any(visible(w, True) for w in ("Update", "UPDATE", "Install", "INSTALL")))
        for w in ("Update", "UPDATE", "Install", "INSTALL"):
            if visible(w, True):
                tap(w, wait=15)
                break
    check("the update installs", version() == "99.0.0", version())
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(5)
    tap("Menu")
    tap("Bookmarks")
    check("and keeps bookmarks", sees("kept title"))
    back()
    settings_end()
    shot("update-done")
    tap("Check now", wait=4)
    check("then it's up to date", sees("You have the newest version"))


def ready():
    """A phone that has only just started still brings its home screen forward by itself."""
    until(lambda: sh("getprop gsm.operator.numeric").strip(" ,\n") != "", 60)
    until(lambda: "launcher" in sh("dumpsys window | grep mCurrentFocus").lower(), 30)
    time.sleep(5)


def browsing(old):
    """Part 1: pages, tabs, ad blocking, desktop sites, bookmarks."""
    go(SITE + "/")
    shot("page")
    r = last("/")
    check("a page loads", "/" in requests)
    check("the ad script is blocked", r.get("ad") == "blocked", str(r))
    check("websites are told it's dark", old or r.get("dark") == "true", str(r))
    check("looks like a normal browser", "; wv" not in r.get("agent", "; wv") and "Version/" not in r.get("agent", ""), r.get("agent", ""))
    check("http is marked not secure", sees("Not secure"))

    tap("Second page", wait=3)
    check("links open", "/second" in requests)
    back(3)
    check("back returns", sees("first", True) or sees("Second page"))

    tap("New window link", wait=4)
    check("a new-window link opens a tab", "/popup" in requests)
    tap("Tabs", wait=2)
    shot("tabs")
    check("both tabs are listed", sees("popup title") and sees("first title"))
    tap("Close popup title", wait=2)
    check("a tab closes", not visible("popup title"))
    tap("New tab", wait=2)

    flash("opening a page in a new tab", lambda: go("10.0.2.2:8099/slow", 1), 12)
    flash("opening a new tab", lambda: (tap("Menu", wait=.7), tap("New tab", wait=1)), 12)
    desktop_site("/fresh", 1 if QUICK else 3)
    if not QUICK:
        desktop_site("/sticky", 1)
    adb("reverse", "tcp:8099", "tcp:8099")  # a second name for the test site
    for go_on in ((True,) if QUICK else (False, True)):
        go(SITE + "/m", 4)
        reports.clear()
        tap("Menu")
        tap("Desktop site", wait=5)
        check("a site can send computers to another address", last("/www").get("host") == "localhost", str(reports))
        if go_on:
            go("localhost:8099/www2", 4)
        reports.clear()
        tap("Menu")
        tap("Desktop site", wait=5)
        want = "/www2" if go_on else "/m"
        check(f"turning it off goes back to the phone address ({want})", last(want).get("host") == "10.0.2.2", str(reports))
    go(SITE + "/bare")
    shot("bare")

    check("left-over ad boxes are hidden", old or last("/bare").get("box") == "0", str(last("/bare")))
    tap("Ad blocker")
    shot("shield")
    check("the shield counts blocks", sees("1 request blocked"))
    tap("Block ads on 10.0.2.2", wait=4)
    check("ads can be allowed on one site", last("/bare").get("ad") != "blocked", str(last("/bare")))
    tap("Ad blocker")
    tap("Block ads on 10.0.2.2", wait=4)
    check("and blocked again", last("/bare").get("ad") == "blocked", str(last("/bare")))

    tap("Menu")
    shot("menu")
    tap("Add bookmark")
    tap("Menu")
    tap("Bookmarks")
    check("bookmarks are kept", sees("bare title"))
    back()
    tap("Menu")
    tap("History")
    shot("history")
    check("history is kept", sees("second title"))
    back()
    tap("Menu")
    tap("Find in page")
    sh("input text page")
    time.sleep(1.5)
    shot("find")
    check("find in page counts matches", sees("1/1"))
    back()
    if visible("Close find"):
        back()
    go(SITE + "/bare")
    check("normal tabs keep cookies", "seen=1" in last("/bare").get("cookie", ""))


def everything_else(old):
    """Part 2: private tabs, links, downloads, errors, settings, restarts."""
    # Private: no cookies from the normal tabs, nothing left behind.
    tap("Menu")
    tap("New private tab", wait=2)
    go(SITE + "/private1")
    if visible("Private tabs need a newer WebView"):
        check("nothing loads in a private tab that can't be private", "/private1" not in requests)
        tap("Tabs", wait=2)
        tap("Close", exact=False, wait=2)
        back()
    else:
        private()

    go(SITE + "/")
    tap("Second page", wait=2, long=True)
    shot("link")
    seen = requests.count("/second")
    tap("Open in new tab", wait=4)
    check("long-pressing a link opens it in a tab", requests.count("/second") > seen)
    back(2)
    check("back closes it again", sees("Mail link"))
    tap("Mail link", wait=2)
    check("app links ask first", sees("Open another app?"))
    tap("Cancel")
    tap("Download link", wait=3)
    shot("download")
    check("downloads ask first", sees("file.bin?"))
    tap("Download", wait=3)
    if visible("Allow", True) or visible("ALLOW", True):  # Android 9 asks before saving
        tap("ALLOW" if visible("ALLOW", True) else "Allow", wait=3)
    time.sleep(4)
    tap("Menu")
    tap("Downloads")
    shot("downloads")
    check("the file is downloaded", sees("file.bin") and "file.bin" in sh("ls /sdcard/Download"), sh("ls /sdcard/Download"))
    back()

    go("nothing-here.invalid", 5)
    shot("error")
    check("a missing site shows an error", sees("Page didn't load"))
    back(3)
    check("back leaves the error", not visible("Page didn't load"))
    go("https://10.0.2.2:8443", 6)
    shot("cert")
    check("a self-signed certificate is explained", sees("Connection isn't private"))
    tap("Continue until", exact=False, wait=5)
    shot("cert2")
    check("and can be accepted on your own network", sees("over https"))
    check("without a padlock", sees("Not secure"))
    if hints and hints[-1][0]:
        phone = hints[-1]
        tap("Menu")
        tap("Desktop site", wait=5)
        check("the newer headers agree about phone or computer", phone[0] == "?1" and hints[-1][0] == "?0" and "WebView" not in phone[2], f"{phone} {hints[-1]}")
        tap("Menu")
        tap("Desktop site", wait=5)
        check("and change back", hints[-1][0] == "?1", str(hints[-1]))
    go(SITE + "/auth", 3)
    check("servers can ask for a password", sees("Sign in to 10.0.2.2"))
    tap("Cancel")

    sh(f"am start -a android.intent.action.VIEW -d {SITE}/external -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(4)
    check("links from other apps open", "/external" in requests)
    sh(f"am start -a android.intent.action.VIEW -d file:///data/data/{PKG}/files/tabs.json -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(2)
    check("other apps can't open files with it", sees("10.0.2.2"))

    tap("Menu")
    tap("Settings")
    shot("settings")
    check("settings open", sees("Search engine"))
    for _ in range(2):
        sh("input swipe 500 1500 500 500 300")
    time.sleep(1)
    shot("settings2")
    check("the full filter lists are in use", any(int(re.match(r"\d+", t)[0]) > 50000 for t, _, _ in nodes() if re.match(r"\d+ rules", t)))
    print("   lists:", [t for t, _, _ in nodes() if "rules." in t])
    back()

    tap("Menu")
    tap("Settings")
    tap("Theme")
    tap("Light", wait=5)
    shot("light")
    tap("Tabs", wait=2)
    shot("light-tabs")
    check("tabs survive a theme change", sees("external title"))
    back()
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")

    if QUICK or old:
        bottom_bar("")
    else:
        bottom_bar("threebutton")
        bottom_bar("gestural")

    before = len(requests)
    sh("input keyevent HOME")
    time.sleep(2)
    sh(f"am force-stop {PKG}")
    sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity")
    time.sleep(5)
    check("the last tab comes back after a restart", "/external" in requests[before:], str(requests[before:]))
    sh("content insert --uri content://settings/system --bind name:s:accelerometer_rotation --bind value:i:0; settings put system user_rotation 1")
    time.sleep(3)
    shot("landscape")
    sh("settings put system user_rotation 0")


def main():
    ready()
    threading.Thread(target=http.server.ThreadingHTTPServer(("0.0.0.0", 8099), Site).serve_forever, daemon=True).start()
    secure = http.server.ThreadingHTTPServer(("0.0.0.0", 8443), Secure)
    subprocess.run("openssl req -x509 -newkey rsa:2048 -nodes -days 30 -subj /CN=10.0.2.2 -addext subjectAltName=IP:10.0.2.2 -keyout /tmp/k.pem -out /tmp/c.pem", shell=True, check=True, capture_output=True)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain("/tmp/c.pem", "/tmp/k.pem")
    secure.socket = tls.wrap_socket(secure.socket, server_side=True, do_handshake_on_connect=False)
    threading.Thread(target=secure.serve_forever, daemon=True).start()
    sh("settings put global window_animation_scale 0; settings put secure show_ime_with_hard_keyboard 0")
    print("Android", sh("getprop ro.build.version.release").strip())
    sh("cmd uimode night no")  # the phone is light; Jumpbox should be dark anyway
    print(adb("install", "-r", "-t", sys.argv[1]).strip())
    adb("logcat", "-c")
    start = time.time()
    print(sh(f"am start -W -n {PKG}/io.github.jumpy224.jumpbox.MainActivity"))
    time.sleep(4)
    shot("start")
    check("starts on the start page", sees("Search or enter address"))
    old = visible("WebView is out of date")  # the Android 10 emulator has one from 2019
    print("   outdated WebView:", old)

    if PART in ("1", "all"):
        browsing(old)
        passwords()
    if PART in ("2", "all"):
        everything_else(old)
    if PART in ("3", "all"):
        tools(old)
        if not QUICK:
            updating(sys.argv[2])

    crash = adb("logcat", "-d", "-b", "crash")
    check("no crashes", PKG not in crash, crash[-3000:])
    print("   app log:", "\n".join(l for l in adb("logcat", "-d").splitlines() if re.search(r"jumpbox|AndroidRuntime", l, re.I))[-2500:])
    print(f"   took {time.time() - start:.0f}s; WebView {re.findall(r'versionName=(\S+)', sh('dumpsys package com.google.android.webview'))[:1]}")
    print(f"{len(failed)} failed" + "".join("\n  - " + f for f in failed))
    sys.exit(bool(failed))


if __name__ == "__main__":
    main()
