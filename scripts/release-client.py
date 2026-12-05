"""Version a disposable release checkout and collect its native archive."""
import argparse
from pathlib import Path
import re
import shutil
import tomllib

TAG = re.compile(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\Z")
ROOT = Path(__file__).resolve().parents[1]


def prepare(root, tag):
    if not TAG.fullmatch(tag):
        raise ValueError("Release tag must be vX.Y.Z, without leading zeros")
    version = tag[1:]
    manifest_path = root / "Cargo.toml"
    lock_path = root / "Cargo.lock"
    manifest = manifest_path.read_text()
    lock = lock_path.read_text()
    package = tomllib.loads(manifest)["package"]
    if package["name"] != "gameroom":
        raise ValueError("Unexpected Cargo package")
    matching = [p for p in tomllib.loads(lock)["package"] if p["name"] == "gameroom"]
    if len(matching) != 1 or matching[0]["version"] != package["version"]:
        raise ValueError("Cargo.toml and Cargo.lock root versions disagree")
    manifest, changed_manifest = re.subn(
        r'(?m)^(\[package\]\n(?:(?!\[)[^\n]*\n)*?version = ")[^"]+("$)',
        lambda match: match[1] + version + match[2], manifest,
    )
    lock, changed_lock = re.subn(
        r'(?m)^(name = "gameroom"\nversion = ")[^"]+("$)',
        lambda match: match[1] + version + match[2], lock,
    )
    if (changed_manifest, changed_lock) != (1, 1):
        raise ValueError("Could not safely update Cargo root version")
    manifest_path.write_text(manifest)
    lock_path.write_text(lock)
    for platform in ("linux", "windows"):
        directory = root / "build" / platform
        directory.mkdir(parents=True, exist_ok=True)
        (directory / "VERSION.txt").write_text(tag + "\n")


def collect(root, tag, platform):
    if not TAG.fullmatch(tag):
        raise ValueError("Invalid release tag")
    suffix = {"linux": "Linux-x64.tar.gz", "windows": "Windows-x64.zip"}[platform]
    destination = root / "build" / "release"
    destination.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(root / "build" / f"Gameroom-{suffix}", destination / f"Gameroom-{tag}-{suffix}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("prepare", "collect"))
    parser.add_argument("tag")
    parser.add_argument("platform", nargs="?", choices=("linux", "windows"))
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(ROOT, args.tag)
    elif args.platform:
        collect(ROOT, args.tag, args.platform)
    else:
        parser.error("collect requires a platform")
