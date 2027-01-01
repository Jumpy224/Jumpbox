#!/usr/bin/env python3
"""Releasing everything, or one side first, keeps every change in the right place."""
import datetime
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "tools"))
import changelog  # noqa: E402

DAY = datetime.date(2027, 1, 4)
TEXT = """# News

Hello.

## Next

### Everyone
- both

### Windows
- win

### Android
- phone

## 0.1.0 (3 January 2027)

### Linux and Windows
- first
"""


def get(text):
    return {t: c for t, c in changelog.parse(text)[1]}


everything = changelog.release(TEXT, "0.2.0", "all", DAY)
v = get(everything)
assert list(v) == ["Next", "0.2.0 (4 January 2027)", "0.1.0 (3 January 2027)"]
assert v["Next"] == {} and v["0.2.0 (4 January 2027)"] == {"Everyone": ["both"], "Windows": ["win"], "Android": ["phone"]}
assert everything.startswith("# News\n\nHello.\n\n## Next\n\n## 0.2.0 (4 January 2027)\n\n### Everyone\n- both\n")

# The desktop first, then the phone.
desktop = changelog.release(TEXT, "0.2.0", "desktop", DAY)
v = get(desktop)
assert v["Next"] == {"Android": ["both", "phone"]}
assert v["0.2.0 (4 January 2027)"] == {"Linux and Windows": ["both"], "Windows": ["win"]}
phone = get(changelog.release(desktop, "0.2.1", "android", DAY))
assert phone["Next"] == {} and phone["0.2.1 (4 January 2027)"] == {"Android": ["both", "phone"]}

# Trying again after a failed release, with another change in the meantime.
again = desktop.replace("## Next\n", "## Next\n\n### Linux\n- late\n", 1)
v = get(changelog.release(again, "0.2.0", "desktop", DAY + datetime.timedelta(1)))
assert v["0.2.0 (5 January 2027)"] == {"Linux and Windows": ["both"], "Windows": ["win"], "Linux": ["late"]}
assert v["Next"] == {"Android": ["both", "phone"]}
assert list(v).count("0.2.0 (5 January 2027)") == 1 and len(v) == 3

# Nothing written down.
v = get(changelog.release(everything, "0.3.0", "android", DAY))
assert v["0.3.0 (4 January 2027)"] == {"Android": [changelog.QUIET]}

assert changelog.notes(everything, "0.2.0", "all").count("- ") == 3
assert changelog.notes(everything, "0.2.0", "android") == "### Everyone\n- both\n\n### Android\n- phone"

# The real one is well formed, and writing it back changes nothing.
real = (ROOT / "CHANGELOG.md").read_text()
assert changelog.write(*changelog.parse(real)) == real
print("The changelog is fine")
