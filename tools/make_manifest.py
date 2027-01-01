#!/usr/bin/env python3
"""Write the update files for a release: make_manifest.py <version> <folder> <all|desktop|android>

"all" also writes update.json, which Jumpbox 0.7.0 and older read.
"""
import hashlib
import json
import pathlib
import sys

DESKTOP = {"linux-x86_64": "jumpbox-linux-x86_64", "linux-deb-x86_64": "jumpbox-linux-x86_64.deb", "windows-x86_64": "jumpbox-windows-x86_64.exe"}
ANDROID = {"android": "jumpbox-android.apk"}
WRITE = {
    "desktop": {"update-desktop.json": DESKTOP},
    "android": {"update-android.json": ANDROID},
    "all": {"update-desktop.json": DESKTOP, "update-android.json": ANDROID, "update.json": DESKTOP | ANDROID},
}

version, folder, what = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
for manifest, programs in WRITE[what].items():
    files = {}
    for platform, name in programs.items():
        data = (folder / name).read_bytes()
        files[platform] = {"name": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
    (folder / manifest).write_text(json.dumps({"version": version, "files": files}, indent=2) + "\n")
