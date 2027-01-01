"""Uses the real program on Linux the way a person does: what's on screen comes from the
accessibility tree, and clicks and typing from a real mouse and keyboard (xdotool).

Every App has its own home folder and session bus, so it never touches yours. The accessibility
library remembers the first bus it sees: use one App per process.
"""
import base64
import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time

failed = []
WORK = pathlib.Path(tempfile.gettempdir()) / "jumpbox-test"
# Only the accessibility service. The usual list would also start the desktop's file chooser and wallet.
BUS = """<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen><servicedir>{dir}</servicedir>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>"""


def check(what, ok, detail=""):
    print(("ok    " if ok else "FAIL  ") + what + (f"   {detail}" if not ok and detail != "" else ""), flush=True)
    if not ok:
        failed.append(what)
        picture(f"fail-{os.path.basename(sys.argv[-1])}-{len(failed)}")


def until(f, within=10, every=.25):
    end = time.time() + within
    while True:
        r = f()
        if r or time.time() > end:
            return r
        time.sleep(every)


def picture(name):
    """Kept as a file, and small in the output for where that's all there is to go by."""
    file = WORK / f"{name}.png"
    subprocess.run(["import", "-window", "root", str(file)], capture_output=True)
    if os.environ.get("CI"):
        small = subprocess.run(["convert", str(file), "-resize", "900x", "-quality", "50", "jpg:-"], capture_output=True).stdout
        print(f"@@shot {name} {base64.b64encode(small).decode()}", flush=True)


def x(*args):
    return subprocess.run(["xdotool", *map(str, args)], capture_output=True, text=True).stdout.strip()


class App:
    last = None

    def __init__(self, home=None, path=""):
        self.home = pathlib.Path(home or tempfile.mkdtemp(prefix="jumpbox-home-"))
        self.data = self.home / ".local/share/Jumpbox"
        self.data.mkdir(parents=True, exist_ok=True)
        services = self.home / ".bus"
        services.mkdir(exist_ok=True)
        (services / "org.a11y.Bus.service").write_text("[D-BUS Service]\nName=org.a11y.Bus\nExec=/usr/libexec/at-spi-bus-launcher\n")
        (self.home / ".config").mkdir(exist_ok=True)
        (self.home / ".config/user-dirs.dirs").write_text('XDG_DOWNLOAD_DIR="$HOME/Downloads"\n')
        (services / "bus.conf").write_text(BUS.format(dir=services))
        out = subprocess.run(["dbus-daemon", f"--config-file={services}/bus.conf", "--fork", "--print-address=1", "--print-pid=1"], capture_output=True, text=True, check=True).stdout.split()
        self.bus = int(out[1])
        new = {"DBUS_SESSION_BUS_ADDRESS": out[0], "XDG_RUNTIME_DIR": tempfile.mkdtemp(prefix="jumpbox-run-")}
        os.environ.update(new)
        self.env = {k: v for k, v in os.environ.items() if "proxy" not in k.lower()}
        self.env.update(HOME=str(self.home), XDG_DATA_HOME=str(self.home / ".local/share"), XDG_CONFIG_HOME=str(self.home / ".config"), GTK_A11Y="atspi")
        self.env["PATH"] = f"{path}:{self.env['PATH']}" if path else self.env["PATH"]
        subprocess.run(["dbus-send", "--session", "--print-reply", "--dest=org.a11y.Bus", "/org/a11y/bus", "org.freedesktop.DBus.Properties.Set",
                        "string:org.a11y.Status", "string:IsEnabled", "variant:boolean:true"], env=self.env, capture_output=True, check=True)
        self.process = None
        App.last = self

    def start(self, program, *urls):
        self.process = subprocess.Popen([str(program), *urls], env=self.env, stdout=open(self.home / "app.log", "a"), stderr=subprocess.STDOUT)
        self.find_window()

    def find_window(self):
        self.window = until(lambda: x("search", "--onlyvisible", "--class", "jumpbox").split(), 30)
        if not self.window:
            print(self.said())
            raise Exception("Jumpbox has no window")
        x("windowactivate", "--sync", self.window[-1])
        if not until(lambda: find("Search or enter address"), 20):
            raise Exception("the toolbar didn't show up")

    def stop(self):
        """Closes the window, like a person would, and waits for everything to be saved."""
        subprocess.run(["wmctrl", "-c", "Jumpbox"], capture_output=True)
        try:
            self.process.wait(10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            raise Exception("Jumpbox didn't close")

    def end(self):
        subprocess.run(["pkill", "-9", "-x", "jumpbox"])
        if self.bus:
            os.kill(self.bus, 15)  # the next one can't have accessibility while this is around
        self.bus = None

    def said(self):
        return (self.home / "app.log").read_text(errors="replace")[-3000:]

    def saved(self, name):
        try:
            return json.loads((self.data / name).read_text())
        except (FileNotFoundError, json.JSONDecodeError):
            return None


def tree():
    """Everything on screen: (role, name, x, y, width, height, node)."""
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi
    out = []

    def walk(n, depth):
        if n is None or depth > 40:
            return
        try:
            if n.get_state_set().contains(Atspi.StateType.SHOWING):
                e = n.get_extents(Atspi.CoordType.SCREEN)
                out.append((n.get_role_name(), n.get_name() or "", e.x, e.y, e.width, e.height, n))
            for i in range(n.get_child_count()):
                walk(n.get_child_at_index(i), depth + 1)
        except Exception:  # it went away while we were looking
            pass

    desktop = Atspi.get_desktop(0)
    for i in range(desktop.get_child_count()):
        walk(desktop.get_child_at_index(i), 0)
    return out


def said(node):
    """What it says, for things without a name."""
    from gi.repository import Atspi
    try:
        if node.get_text_iface():
            return Atspi.Text.get_text(node, 0, -1).replace("\ufffc", "").strip()
    except Exception:
        pass
    return ""


def find(name, role=None, part=False, plain=False):
    """plain: text that isn't a button, link or box."""
    if plain:
        return next((n for n in reversed(tree()) if n[4] > 0 and said(n[6]) == name), None)
    hits = [n for n in tree() if n[4] > 0 and (role is None or n[0] == role)]
    return next((n for n in hits if n[1] == name), None) or (next((n for n in hits if name in n[1]), None) if part else None)


def click(name, role=None, part=False, plain=False, within=10):
    if not until(lambda: find(name, role, part, plain), within):
        for n in tree():
            if n[1]:
                print("   ", n[0], repr(n[1][:90]), n[2:6])
        raise Exception(f"not on screen: {name}")
    time.sleep(.2)  # it may still be moving into place
    _, _, left, top, width, height, _ = find(name, role, part, plain)
    x("mousemove", left + width // 2, top + height // 2, "sleep", .05, "click", 1)
    time.sleep(.3)


def key(*keys):
    x("key", "--delay", 40, *keys)
    time.sleep(.3)


def write(text):
    x("type", "--delay", 20, text)
    time.sleep(.2)


def go(url):
    key("ctrl+l")
    write(url)
    key("Return")


def words():
    """All the text on screen."""
    return "\n".join(t for t in (said(n[6]) or n[1] for n in tree()) if t)


def sees(text, within=8):
    return bool(until(lambda: text in words(), within))
