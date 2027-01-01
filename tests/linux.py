#!/usr/bin/env python3
"""Uses the real program on Linux. Needs a screen (Xvfb will do) with a window manager.

    sudo apt install xvfb openbox xdotool wmctrl at-spi2-core gir1.2-atspi-2.0 python3-gi pkexec minisign imagemagick
    tests/linux-files.sh /tmp/jumpbox-files
    xvfb-run -s "-screen 0 1280x900x24" sh -c "openbox & tests/linux.py /tmp/jumpbox-files"

It installs and removes the .deb, so run it where you don't have Jumpbox installed that way. Name
one or more parts after the folder to run just those.
"""
import http.server
import json
import os
import pathlib
import shutil
import subprocess
import sys
import threading
import time

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))
from linux_app import App, WORK, check, click, failed, find, go, key, sees, until, words, write  # noqa: E402

SITE = "http://127.0.0.1:8097"
FILES = pathlib.Path(sys.argv[1]).resolve()
NOW = json.loads((FILES / "old/update-desktop.json").read_text())["version"]
ROOT = [] if os.geteuid() == 0 else ["sudo", "-n"]
requests = []

PAGE = "<!doctype html><title>{0}</title><h1>{0}</h1>"
# Everything a website might try to get Jumpbox to do for it.
HOSTILE = PAGE.format("hostile") + """<script>
const orders=[{cmd:'open',url:'/opened'},{cmd:'settings_reset'},{cmd:'bookmarks_export'},{cmd:'news'},{cmd:'update'},
 {cmd:'bookmarks_import',file:'<!DOCTYPE NETSCAPE-Bookmark-file-1><DL><DT><A HREF="https://planted.example/">planted</A></DL>'},
 {cmd:'settings_save',settings:{homepage:'https://planted.example/'}}];
const send=()=>{for(const o of orders)try{window.ipc.postMessage(JSON.stringify({...o,url:location.origin+(o.url||'')}))}catch(e){}};
send();
fetch('jumpbox://settings/').then(()=>fetch('/read'),()=>fetch('/refused'));
// On the way to one of our pages, the address already says so.
if(location.search)setTimeout(()=>{location.href='jumpbox://settings/';setInterval(send,0)},500);
</script>"""


class Site(http.server.SimpleHTTPRequestHandler):
    def do_GET(self):
        requests.append(self.path)
        if self.path.startswith("/update/") and Site.updates:
            self.path = "/" + Site.updates + self.path[len("/update"):]
            return super().do_GET()
        name = self.path.split("?")[0].strip("/") or "home"
        if name == "slow-list":
            Site.hold.wait(60)
        body = (HOSTILE if name == "hostile" else PAGE.format(name)).encode()
        self.send_response(404 if self.path.startswith("/update/") else 200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


Site.hold = threading.Event()  # a filter list that arrives when we say so
Site.updates = ""  # the folder updates come from, if there are any


def tab(title, within=15):
    return until(lambda: title in words().split("\n"), within)


def everyday():
    """Tabs, a restart, and nothing about news on a first start."""
    app = App()
    app.start(FILES / "jumpbox", f"{SITE}/one")
    check("opens a page", sees("one"))
    check("a new profile has no news", not find("What's new"))
    key("ctrl+t")
    go(f"{SITE}/two")
    check("opens another in a new tab", sees("two") and tab("one"))
    app.stop()
    check("remembers the tabs", [t["url"] for t in app.saved("session.json")["tabs"]][-2:] == [f"{SITE}/one", f"{SITE}/two"], app.saved("session.json"))
    app.start(FILES / "jumpbox")
    check("brings them back", sees("two") and tab("one"))
    app.start(FILES / "jumpbox", f"{SITE}/three")
    check("a second start opens a tab in the first", sees("three") and len(app.saved("instance.json") or {}) > 0)
    app.end()


def hostile():
    app = App()
    (app.data / "settings.json").write_text('{"homepage": "https://mine.example/"}')
    app.start(FILES / "jumpbox", f"{SITE}/hostile")
    check("a website can't read our pages", until(lambda: "/refused" in requests) and "/read" not in requests, requests)
    for _ in range(3):
        go(f"{SITE}/hostile?and-leave")
        time.sleep(2)
    check("can't open tabs", "/opened" not in requests)
    app.stop()
    check("can't touch the settings", app.saved("settings.json")["homepage"] == "https://mine.example/")
    check("can't add or export bookmarks", not (app.saved("bookmarks.json") or {}).get("items") and not (app.home / "Downloads").exists())
    app.end()


BOOKMARKS = """<!DOCTYPE NETSCAPE-Bookmark-file-1>
<META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
<TITLE>Bookmarks</TITLE>
<H1>Bookmarks</H1>
<DL><p>
    <DT><H3 PERSONAL_TOOLBAR_FOLDER="true">Bookmarks bar</H3>
    <DL><p>
        <DT><A HREF="{0}/one" ADD_DATE="1700000002" ICON="data:image/png;base64,iVBORw0KGgo=">First &amp; best</A>
        <DT><H3>Wörk</H3>
        <DL><p>
            <DT><A HREF="https://work.example/"><img src=x onerror=alert(1)>Docs</A>
        </DL><p>
        <DT><A HREF="javascript:alert(1)">Script</A>
    </DL><p>
    <DT><A HREF="https://other.example/">Loose</A>
</DL><p>
"""


def choose_file(path, meanwhile=lambda: None):
    click("Import…")
    button = lambda: find("Open", "push button") or find("Open", "button")
    if not until(button, 10):
        raise Exception("no file chooser")
    meanwhile()
    for _ in range(4):  # it takes a moment before it listens
        time.sleep(.7)
        key("ctrl+l")
        key("ctrl+a")
        write(str(path))
        if until(lambda: str(path) in words(), 2):
            break
    for _ in range(3):  # the first one may only close the list of suggestions
        key("Return")
        if until(lambda: not button(), 3):
            return
    raise Exception("the file chooser stays open")


def bookmarks():
    app = App()
    good, bad = app.home / "chrome.html", app.home / "page.html"
    good.write_text(BOOKMARKS.replace("{0}", SITE))
    bad.write_text("<a href='https://a.example/'>just a page</a>")
    (app.data / "settings.json").write_text(json.dumps({"filter_lists": [{"name": "slow", "url": f"{SITE}/slow-list", "enabled": True}]}))
    app.start(FILES / "jumpbox", "jumpbox://settings")
    click("Privacy & data", "link")
    # The page changes under the file chooser when the ad blocker's lists arrive.
    choose_file(bad, lambda: (Site.hold.set(), time.sleep(3)))
    check("says when it isn't a bookmark file", sees("isn't a bookmark file"), words()[-900:] + app.said())
    choose_file(good)
    check("imports", sees("Imported 3 bookmarks."))
    choose_file(good)
    check("once", sees("You already have all of those."))
    click("Export")
    out = app.home / "Downloads/jumpbox-bookmarks.html"
    check("exports", sees("Saved as jumpbox-bookmarks.html") and out.exists(), words()[-300:])
    click("First & best", plain=True)
    check("they're on the bar", sees("one"))
    app.stop()
    have = [(b["folder"], b["title"], b["url"]) for b in app.saved("bookmarks.json")["items"]]
    check("in the right folders", have == [("", "First & best", f"{SITE}/one"), ("Wörk", "Docs", "https://work.example/"), ("Other bookmarks", "Loose", "https://other.example/")], have)
    (app.data / "bookmarks.json").unlink()
    app.start(FILES / "jumpbox", "jumpbox://settings")
    click("Privacy & data", "link")
    choose_file(out)
    check("what was exported can be imported", sees("Imported 3 bookmarks."))
    app.stop()
    check("and is the same", [(b["folder"], b["title"], b["url"]) for b in app.saved("bookmarks.json")["items"]] == have, app.saved("bookmarks.json"))
    app.end()


def news():
    """Updated from 0.8.0, which didn't keep its version."""
    app = App()
    (app.data / "stats.json").write_text('{"total_blocked": 5, "last_update_check": 1}')
    (app.data / "session.json").write_text("{}")
    log = (pathlib.Path(__file__).resolve().parent.parent / "CHANGELOG.md").read_text()
    told = f"## {NOW} (" in log
    app.start(FILES / "jumpbox", f"{SITE}/one")
    check("offers what's new after an update", bool(until(lambda: find("What's new"), 5)) == told)
    if told:
        click("What's new", "push button")
        change = log.split(f"## {NOW} (")[1].split("\n- ")[1].split("\n")[0]
        check("and shows it", sees(change), change)
        check("once", until(lambda: not find("What's new", "push button"), 5))
    app.stop()
    app.start(FILES / "jumpbox")
    time.sleep(1)
    check("not at the next start", not find("What's new", "push button"))
    check("counts as seen", until(lambda: (app.saved("stats.json") or {}).get("last_version") == NOW), app.saved("stats.json"))
    app.end()


def update():
    """Installed in the home folder, by install.sh."""
    Site.updates = "update"
    app = App()
    program = app.home / ".local/bin/jumpbox"
    program.parent.mkdir(parents=True)
    shutil.copy(FILES / "jumpbox", program)
    app.start(program, f"{SITE}/one")
    click("Update to 99.0.0", within=20)
    check("installs", bool(until(lambda: find("Restart to update"), 30)), app.said())
    check("the signed program", program.read_bytes() == (FILES / "update/jumpbox-linux-x86_64").read_bytes())
    check("and keeps the old one", program.with_name("jumpbox.previous").read_bytes() == (FILES / "jumpbox").read_bytes())
    click("Restart to update")
    check("restarts", until(lambda: app.process.poll() is not None, 15) and tab("one", 20))
    app.end()


def installed():
    return subprocess.run(["dpkg-query", "-Wf", "${Version}", "jumpbox"], capture_output=True, text=True).stdout


RULE = pathlib.Path("/etc/polkit-1/rules.d/00-jumpbox-test.rules")


def deb():
    """Installed from the .deb."""
    stand_in = WORK / "bin"
    stand_in.mkdir(parents=True, exist_ok=True)
    closed = stand_in / "pkexec"
    check("installs", not subprocess.run([*ROOT, "apt-get", "install", "-y", "-q", str(FILES / "now.deb")], capture_output=True).returncode and installed() == NOW, installed())
    try:
        entry = pathlib.Path("/usr/share/applications/jumpbox.desktop").read_text()
        check("has a launcher that opens links", "Exec=jumpbox %U" in entry and "x-scheme-handler/https" in entry)
        said = subprocess.run(["pkaction", "--verbose", "--action-id", "io.github.jumpy224.jumpbox.install-update"], capture_output=True, text=True)
        check("asks for an administrator in its own words", "Enter your password to update Jumpbox" in said.stdout and said.stdout.count("auth_admin") == 3, said.stdout + said.stderr)
        swapped()
        check("still the same version", installed() == NOW, installed())

        Site.updates = "update"
        # Nobody is there to close the real question.
        closed.write_text(f"#!/bin/sh\necho \"$@\" > {stand_in}/asked\nexit 126\n")
        closed.chmod(0o755)
        app = App(path=str(stand_in))
        app.start("/usr/bin/jumpbox", f"{SITE}/one")
        click("Update to 99.0.0", within=20)
        asked = until(lambda: (stand_in / "asked").exists() and (stand_in / "asked").read_text(), 30) or ""
        check("closing the question changes nothing", asked.startswith("--disable-internal-agent /usr/bin/jumpbox --install-update /tmp/") and bool(until(lambda: find("Update to 99.0.0"))) and installed() == NOW, asked + app.said())
        closed.unlink()
        if os.geteuid():
            click("Update to 99.0.0")
            check("says so when it isn't allowed", bool(until(lambda: find("Update failed"), 30)) and "didn't allow the update" in app.said() and installed() == NOW, app.said())
            # From here, the answer to exactly this question is yes.
            rule = 'polkit.addRule(function(a, s) { if (a.id == "io.github.jumpy224.jumpbox.install-update") return polkit.Result.YES; });'
            subprocess.run([*ROOT, "tee", str(RULE)], input=rule, text=True, check=True, stdout=subprocess.DEVNULL)
            time.sleep(2)
            click("Update failed")
        else:
            click("Update to 99.0.0")
        check("updates", bool(until(lambda: find("Restart to update"), 60)) and installed() == "99.0.0", app.said() + installed())
        check("leaves nothing behind", not [f for d in ("/tmp", "/run") for f in pathlib.Path(d).glob("jumpbox-update-*")])
        click("Restart to update")
        check("restarts", until(lambda: app.process.poll() is not None, 15) and tab("one", 20))
        running = subprocess.run(["pgrep", "-x", "jumpbox"], capture_output=True, text=True).stdout.split()
        check("into the new one", [os.readlink(f"/proc/{p}/exe") for p in running] == ["/usr/bin/jumpbox"], running)
        check("makes no launcher of its own", not (app.home / ".local/share/applications").exists())
        app.end()
    finally:
        subprocess.run([*ROOT, "rm", "-f", str(RULE)])
        subprocess.run([*ROOT, "apt-get", "purge", "-y", "-q", "jumpbox"], capture_output=True)
    check("and goes away completely", not installed() and not pathlib.Path("/usr/bin/jumpbox").exists())


def swapped():
    """The part that runs as root, given things it should refuse."""
    def run(json_from, deb, as_root=True):
        files = [FILES / json_from / "update-desktop.json", FILES / json_from / "update-desktop.json.minisig", deb]
        r = subprocess.run([*(ROOT if as_root else []), "/usr/bin/jumpbox", "--install-update", *map(str, files)], capture_output=True, text=True)
        return r.returncode, r.stderr

    real = FILES / "update/jumpbox-linux-x86_64.deb"
    WORK.mkdir(exist_ok=True)
    fake, link = WORK / "fake.deb", WORK / "link.deb"
    fake.write_bytes(real.read_bytes() + b"x")
    link.unlink(missing_ok=True)
    link.symlink_to(real)
    for what, deb in (("another package", FILES / "now.deb"), ("a changed one", fake), ("a link", link), ("a folder", WORK), ("nothing", WORK / "none")):
        code, said = run("update", deb)
        check(f"refuses {what}", code == 1 and said.strip() and installed() == NOW, (code, said))
    forged = WORK / "forged"
    forged.mkdir(exist_ok=True)
    m = json.loads((FILES / "update/update-desktop.json").read_text())
    (forged / "update-desktop.json").write_text(json.dumps(m).replace("99.0.0", "99.0.1"))
    shutil.copy(FILES / "update/update-desktop.json.minisig", forged)
    code, said = run(forged, real)
    check("refuses a forged release", code == 1 and "isn't signed" in said, (code, said))
    code, said = run("old", FILES / "old/jumpbox-linux-x86_64.deb")
    check("has nothing to do for a version that isn't newer", code == 0 and installed() == NOW, (code, said))
    if ROOT:
        code, said = run("update", real, as_root=False)
        check("does nothing without root", code == 2, (code, said))


PARTS = [everyday, hostile, bookmarks, news, update, deb]


def main():
    wanted = sys.argv[2:]
    if len(wanted) == 1:
        WORK.mkdir(exist_ok=True)
        os.chdir(FILES)
        http.server.ThreadingHTTPServer.allow_reuse_address = True
        threading.Thread(target=http.server.ThreadingHTTPServer(("127.0.0.1", 8097), Site).serve_forever, daemon=True).start()
        try:
            {p.__name__: p for p in PARTS}[wanted[0]]()
        except Exception as e:
            check("runs to the end", False, repr(e))
        finally:
            if App.last:
                App.last.end()
        sys.exit(bool(failed))
    # One process each: see linux_app.py.
    bad = []
    for name in wanted or [p.__name__ for p in PARTS]:
        print("--", name, flush=True)
        if subprocess.run([sys.executable, __file__, sys.argv[1], name], timeout=400).returncode:
            bad.append(name)
    print("\n" + (f"went wrong: {', '.join(bad)}" if bad else "all good"))
    sys.exit(bool(bad))


main()
