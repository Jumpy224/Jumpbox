#!/usr/bin/env python3
"""Write update.json for a release: make_manifest.py <version> <folder with the programs>"""
import hashlib
import json
import pathlib
import sys

version, folder = sys.argv[1], pathlib.Path(sys.argv[2])
files = {}
for platform, name in {"linux-x86_64": "jumpbox-linux-x86_64", "windows-x86_64": "jumpbox-windows-x86_64.exe",
                       "android": "jumpbox-android.apk"}.items():
    data = (folder / name).read_bytes()
    files[platform] = {"name": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
(folder / "update.json").write_text(json.dumps({"version": version, "files": files}, indent=2) + "\n")
