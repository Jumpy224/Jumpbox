#!/usr/bin/env python3
"""Write THIRD-PARTY-LICENSES.txt: every library built into Jumpbox, with its licence text.

Run after changing dependencies: python3 tools/third_party.py
"""
import json
import pathlib
import subprocess

TARGETS = ["x86_64-unknown-linux-gnu", "x86_64-pc-windows-msvc"]
root = pathlib.Path(__file__).resolve().parent.parent
used = {}
for target in TARGETS:
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--format-version=1", "--locked", "--filter-platform", target], cwd=root))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo, seen = [meta["resolve"]["root"]], set()
    while todo:
        node = todo.pop()
        if node in seen:
            continue
        seen.add(node)
        # Only what ends up in the program, not build tools.
        todo += [d["pkg"] for d in nodes[node]["deps"] if any(k["kind"] is None for k in d["dep_kinds"])]
    for i in seen - {meta["resolve"]["root"]}:
        used[(packages[i]["name"], packages[i]["version"])] = packages[i]

texts, missing, table = {}, [], []
for (name, version), p in sorted(used.items()):
    table.append(f"{name} {version}  ({p['license'] or 'see text'})  {p['repository'] or ''}".rstrip())
    folder = pathlib.Path(p["manifest_path"]).parent
    files = sorted(f for f in folder.iterdir()
                   if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE", "UNLICENSE")))
    if not files:
        missing.append(f"{name} {version} ({p['license']})")
    for f in files:
        texts.setdefault(f.read_text(errors="replace").strip(), []).append(f"{name} {version}")

out = ["Jumpbox includes the open-source libraries below. Each stays under its own licence.",
       "Source code for all of them is available from the addresses listed, and from https://crates.io.", "", *table]
if missing:
    out += ["", "These don't ship a licence file; the licence named above applies:", *("  " + m for m in missing)]
for text, names in texts.items():
    out += ["", "=" * 80, *sorted(set(names)), "-" * 80, text]
(root / "THIRD-PARTY-LICENSES.txt").write_text("\n".join(out) + "\n")
print(f"{len(used)} libraries, {len(texts)} licence texts, {len(missing)} without a file")
