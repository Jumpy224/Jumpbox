#!/usr/bin/env python3
"""The changelog, at release time. <what> is all, desktop or android.

changelog.py release <version> <what>   give the changes under "Next" that version and today's date
changelog.py notes <version> <what>     print what goes on the release page
"""
import datetime
import pathlib
import re
import sys

FILE = pathlib.Path(__file__).resolve().parent.parent / "CHANGELOG.md"
# In the order they're listed. src/changelog.rs knows the same names.
HEADINGS = {
    "Everyone": ("desktop", "android"),
    "Linux and Windows": ("desktop",),
    "Linux": ("desktop",),
    "Windows": ("desktop",),
    "Android": ("android",),
}
QUIET = "Small fixes."


def parse(text):
    """(what comes before the versions, [(title, {heading: [change]})]). Stops at anything it doesn't know."""
    intro, versions, changes = [], [], None
    for n, line in enumerate(text.splitlines(), 1):
        if line.startswith("## "):
            title = line[3:].strip()
            if title != "Next" and not re.fullmatch(r"\d+\.\d+\.\d+ \(\d{1,2} [A-Z][a-z]+ \d{4}\)", title):
                sys.exit(f"CHANGELOG.md line {n}: a version looks like '## 1.2.3 (4 January 2027)'")
            versions.append((title, {}))
            changes = None
        elif not versions:
            intro.append(line)
        elif line.startswith("### "):
            if line[4:] not in HEADINGS:
                sys.exit(f"CHANGELOG.md line {n}: the heading has to be one of {', '.join(HEADINGS)}")
            changes = versions[-1][1].setdefault(line[4:], [])
        elif line.startswith("- ") and changes is not None:
            changes.append(line[2:].strip())
        elif line.strip():
            sys.exit(f"CHANGELOG.md line {n}: every change is one line that starts with '- ', under a heading")
    return "\n".join(intro).strip(), versions


def section(changes):
    return "\n\n".join(f"### {h}\n" + "\n".join(f"- {c}" for c in changes[h]) for h in HEADINGS if changes.get(h))


def write(intro, versions):
    parts = [intro] + [f"## {t}\n\n{section(c)}".strip() for t, c in versions]
    return "\n\n".join(parts) + "\n"


def release(text, version, what, today):
    intro, versions = parse(text)
    waiting = dict(versions.pop(0)[1]) if versions and versions[0][0] == "Next" else {}
    now = {}
    if what == "all":
        now, waiting = waiting, {}
    else:
        # A change for everyone that comes out on one side first is news on the other side later.
        ours, theirs = ("Linux and Windows", "Android") if what == "desktop" else ("Android", "Linux and Windows")
        everyone = waiting.pop("Everyone", [])
        now = {h: waiting.pop(h) for h in list(waiting) if what in HEADINGS[h]}
        if everyone:
            now[ours] = everyone + now.get(ours, [])
            waiting[theirs] = everyone + waiting.get(theirs, [])
    at = next((i for i, (t, _) in enumerate(versions) if t.split(" ")[0] == version), None)
    if at is not None:
        # The last try failed after this step. Whatever has been added since belongs with it.
        for h, c in versions[at][1].items():
            now[h] = c + [x for x in now.get(h, []) if x not in c]
        versions.pop(at)
    if not now:
        now = {{"all": "Everyone", "desktop": "Linux and Windows", "android": "Android"}[what]: [QUIET]}
    title = f"{version} ({today.day} {today:%B %Y})"
    return write(intro, [("Next", waiting), (title, now)] + versions)


def notes(text, version, what):
    for title, changes in parse(text)[1]:
        if title.split(" ")[0] == version:
            return section({h: c for h, c in changes.items() if what == "all" or what in HEADINGS[h]})
    sys.exit(f"CHANGELOG.md has nothing about {version}")


if __name__ == "__main__":
    do, version, what = sys.argv[1:]
    if what not in ("all", "desktop", "android"):
        sys.exit(__doc__)
    text = FILE.read_text()
    if do == "release":
        FILE.write_text(release(text, version, what, datetime.datetime.now(datetime.timezone.utc)))
    elif do == "notes":
        print(notes(text, version, what))
    else:
        sys.exit(__doc__)
