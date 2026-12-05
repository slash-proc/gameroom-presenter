"""Small release-metadata checks; no Sunshine, network, or credentials needed."""
import importlib.util
from pathlib import Path
import shutil
import tempfile
import tomllib
import unittest

spec = importlib.util.spec_from_file_location("release", Path(__file__).with_name("release-client.py"))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory()
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copyfile(release.ROOT / name, self.root / name)

    def test_version_updates_only_root_package_and_collects_archive(self):
        before = tomllib.loads((self.root / "Cargo.lock").read_text())["package"]
        release.prepare(self.root, "v12.34.56")
        manifest = tomllib.loads((self.root / "Cargo.toml").read_text())
        self.assertEqual(manifest["package"]["version"], "12.34.56")
        after = tomllib.loads((self.root / "Cargo.lock").read_text())["package"]
        for original, updated in zip(before, after, strict=True):
            if original["name"] == "gameroom":
                original["version"] = "12.34.56"
            self.assertEqual(original, updated)
        for platform in ("linux", "windows"):
            self.assertEqual((self.root / "build" / platform / "VERSION.txt").read_text(), "v12.34.56\n")
        (self.root / "build" / "Gameroom-Windows-x64.zip").write_bytes(b"archive")
        release.collect(self.root, "v12.34.56", "windows")
        self.assertEqual((self.root / "build" / "release" / "Gameroom-v12.34.56-Windows-x64.zip").read_bytes(), b"archive")

    def test_invalid_tags_never_modify_manifests(self):
        original = (self.root / "Cargo.toml").read_bytes()
        for tag in ("1.2.3", "v01.2.3", "v1.02.3", "v1.2.03", "v1.2.3-rc.1", "v1.2.3+meta", "v1.2.3\n"):
            with self.subTest(tag=tag), self.assertRaises(ValueError):
                release.prepare(self.root, tag)
        self.assertEqual((self.root / "Cargo.toml").read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
