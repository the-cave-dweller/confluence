"""Offline tests of the native release gate."""
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tools"))
import release


class Release(unittest.TestCase):
    sha = "a" * 40

    def test_metadata(self):
        self.assertIn("MIT License", Path("LICENSE").read_text())
        self.assertTrue(release.version())
        self.assertNotIn("secrets.TELEGRAM", Path(".github/workflows/deb.yml").read_text())

    def test_first_and_later_builds(self):
        self.assertEqual(release.tag_for("1.1.0", self.sha, []), ("v1.1.0", False))
        old = [dict(tag_name="v1.1.0", target_commitish="b" * 40, draft=False, prerelease=False)]
        self.assertEqual(release.tag_for("1.1.0", self.sha, old), ("v1.1.0-build.aaaaaaaaaaaa", True))
        self.assertEqual(release.tag_for("1.1.0", "b" * 40, old), ("v1.1.0", False))
        self.assertEqual(release.tag_for("1.10.0", self.sha, old), ("v1.10.0", False))
        with self.assertRaises(ValueError):
            release.tag_for("1.0.9", self.sha, old)

    def test_incomplete_or_corrupt(self):
        files = {"install.sh": Path("tools/install.sh")}
        with self.assertRaises(ValueError):
            release.check_assets([], files)
        with self.assertRaises(ValueError):
            release.check_assets([dict(name="install.sh", state="uploaded", digest="bad")], files)
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(FileNotFoundError):
                release.packages(Path(tmp), "1.0.0")

    def simulate(self, corrupt=False, advance=False):
        self.published = False
        item = Path("tools/install.sh")
        draft = dict(id=1, tag_name="v1.2.0", target_commitish=self.sha, draft=True,
                     prerelease=False, assets=[], html_url="test-release")
        def api(endpoint, *args):
            if endpoint == "git/ref/heads/main":
                return {"object": {"sha": "b" * 40 if advance and draft["assets"] else self.sha}}
            if endpoint.startswith(("releases?", "git/matching-refs/")):
                return []
            if endpoint == "releases":
                self.assertIn("draft=true", args)
                return draft
            if endpoint == "releases/1":
                if args:
                    self.assertIn("draft=false", args)
                    self.assertIn("make_latest=true", args)
                    self.published = True
                    draft["draft"] = False
                return draft
            if endpoint == "git/ref/tags/v1.2.0":
                return {"object": {"sha": self.sha}}
            self.fail(endpoint)
        def upload(command, check):
            self.assertEqual(command[:4], ["gh", "release", "upload", "v1.2.0"])
            draft["assets"].append(dict(name=item.name, state="uploaded",
                                        digest="bad" if corrupt else "sha256:" + release.digest(item)))
        with patch.object(release, "api", api), patch("subprocess.run", upload):
            release.publish("1.2.0", self.sha, {item.name: item})

    def test_publish_after_verifying(self):
        self.simulate()
        self.assertTrue(self.published)

    def test_upload_corrupt(self):
        with self.assertRaises(ValueError):
            self.simulate(corrupt=True)
        self.assertFalse(self.published)

    def test_advanced_head(self):
        with self.assertRaises(ValueError):
            self.simulate(advance=True)
        self.assertFalse(self.published)


if __name__ == "__main__":
    unittest.main()
