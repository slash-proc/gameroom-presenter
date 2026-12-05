"""Fetch and verify the explicitly pinned Windows OpenSSL source archive."""
import hashlib
import json
from pathlib import Path
import re
import urllib.request

root = Path(__file__).resolve().parents[1]
pin = json.loads((root / "dependencies.json").read_text())["desktop"]
version, digest = pin["windows_openssl"], pin["windows_openssl_sha256"]
if not re.fullmatch(r"3\.5\.[0-9]+", version) or not re.fullmatch(r"[0-9a-f]{64}", digest):
    raise ValueError("Invalid OpenSSL source pin")
archive = root / "build" / "downloads" / f"openssl-{version}.tar.gz"
archive.parent.mkdir(parents=True, exist_ok=True)
if not archive.exists():
    url = f"https://github.com/openssl/openssl/releases/download/openssl-{version}/{archive.name}"
    with urllib.request.urlopen(url, timeout=120) as response:
        content = response.read()
    if hashlib.sha256(content).hexdigest() != digest:
        raise ValueError("Downloaded OpenSSL archive SHA256 mismatch")
    archive.write_bytes(content)
if hashlib.sha256(archive.read_bytes()).hexdigest() != digest:
    raise ValueError("Cached OpenSSL archive SHA256 mismatch; remove it and retry")
print(f"Verified OpenSSL {version}: {digest}")
