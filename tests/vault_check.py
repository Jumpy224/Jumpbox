#!/usr/bin/env python3
"""Opens a Jumpbox password backup with other people's code (libsodium and the Argon2 authors'
own library), to check that the format is what vault.rs says it is and nothing home-made.

    pip install pynacl argon2-cffi
    JB_VAULT_SAMPLE=/tmp/sample cargo test write_a_sample
    python3 tests/vault_check.py /tmp/sample "correct horse battery"
"""
import base64
import json
import sys

from argon2.low_level import Type, hash_secret_raw
from nacl.bindings import crypto_aead_xchacha20poly1305_ietf_decrypt as decrypt
from nacl.exceptions import CryptoError


def unseal(key, sealed, about):
    raw = base64.b64decode(sealed)
    return decrypt(raw[24:], about.encode(), raw[:24], key)


f = json.load(open(sys.argv[1]))
k = f["kdf"]
outer = hash_secret_raw(sys.argv[2].encode(), base64.b64decode(k["salt"]), k["t"], k["m"], k["p"], 32, Type.ID)
key = unseal(outer, f["key"], f"jumpbox key 1 {f['id']} {f['lock']} {k['m']} {k['t']} {k['p']} {k['salt']}")
data = json.loads(unseal(key, f["data"], f"jumpbox data 1 {f['id']} {f['lock']}"))
assert len(key) == 32 and [(e["site"], e["user"]) for e in data["entries"]] == [("https://bank.example", "jo")], data
assert data["entries"][0]["pass"].startswith("hunter2-")
try:
    unseal(outer, f["data"], f"jumpbox data 1 {f['id']} {f['lock']}")
    sys.exit("the data opened with the wrong key")
except CryptoError:
    print("opened by libsodium: all good")
