#!/usr/bin/env python3
"""Raise the version in Cargo.toml and Cargo.lock: next_version.py <small|big>. Prints the new one.

Every platform shares this number. If the version there hasn't been released yet (no v* tag), it's
used as it is, so trying a failed release again doesn't skip a number.
"""
import pathlib
import re
import subprocess
import sys

toml, lock = pathlib.Path("Cargo.toml"), pathlib.Path("Cargo.lock")
old = re.search(r'(?m)^version = "(\d+)\.(\d+)\.(\d+)"$', toml.read_text())
if not old:
    sys.exit("Cargo.toml has no version like 1.2.3")
now = ".".join(old.groups())
tags = set(subprocess.run(["git", "tag", "--list", "v*"], capture_output=True, text=True, check=True).stdout.split())
new = now
while f"v{new}" in tags:
    a, b, c = map(int, new.split("."))
    new = f"{a}.{b + 1}.0" if sys.argv[1] == "big" else f"{a}.{b}.{c + 1}"
if new != now:
    toml.write_text(toml.read_text().replace(old[0], f'version = "{new}"', 1))
    before = f'name = "jumpbox"\nversion = "{now}"\n'
    text = lock.read_text()
    if text.count(before) != 1:
        sys.exit("Cargo.lock doesn't match Cargo.toml")
    lock.write_text(text.replace(before, f'name = "jumpbox"\nversion = "{new}"\n'))
print(new)
