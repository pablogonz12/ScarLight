#!/usr/bin/env python3
"""Offline tests for the ScarLight release packager, using only synthetic files."""
# SPDX-License-Identifier: GPL-3.0-or-later
import contextlib
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from zipfile import ZipFile

SPEC = importlib.util.spec_from_file_location(
    "packager", Path(__file__).with_name("package_release.py"),
)
packager = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(packager)


class PackageReleaseTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.repo = self.root / "source tree with spaces"
        self.repo.mkdir()
        self.out = self.root / "archive with spaces"
        self.out.mkdir()
        self.git("init", "--quiet")
        for name in packager.BASE_FILES:
            file = self.repo / name
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_text(f"Dummy source for {name}.\n", encoding="utf-8")
        self.base = self.commit()

    def git(self, *args):
        env = dict(os.environ, GIT_CONFIG_GLOBAL=os.devnull, GIT_CONFIG_NOSYSTEM="1")
        return subprocess.check_output(
            ["git", "-C", str(self.repo), "-c", "core.hooksPath=" + os.devnull,
             "-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
             *args],
            env=env, text=True, stderr=subprocess.PIPE,
        ).strip()

    def commit(self):
        self.git("add", "--all")
        self.git("commit", "--quiet", "-m", "Synthetic source fixture")
        return self.git("rev-parse", "HEAD")

    def build(self, revision=None, prototype=True):
        return packager.package(self.repo, revision or self.base, prototype)

    def cli(self, *args, out=None):
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return packager.main([
                "--repo", str(self.repo), "--commit", self.base, "--out",
                str(out or self.out), "--prototype", *args,
            ])

    def test_exact_content_manifest_order_modes_and_date(self):
        results = self.build()
        name = "ScarLight-11.19.2-prototype-linux-source.zip"
        data = results[name]
        self.assertEqual(
            results["SHA256SUMS.txt"],
            f"{hashlib.sha256(data).hexdigest()}  {name}\n".encode(),
        )
        with ZipFile(io.BytesIO(data)) as archive:
            root = name.removesuffix(".zip")
            names = sorted((*packager.BASE_FILES, "RELEASE.json"))
            self.assertEqual(archive.namelist(), [f"{root}/{n}" for n in names])
            manifest = json.loads(archive.read(f"{root}/RELEASE.json"))
            self.assertEqual(manifest["version"], "11.19.2-prototype")
            self.assertEqual(manifest["source_commit"], self.base)
            for record in manifest["files"]:
                internal = f"{root}/{record['path']}"
                self.assertEqual(archive.getinfo(internal).date_time, (1980, 1, 1, 0, 0, 0))
                self.assertEqual(record["mode"], "0644")
                self.assertEqual(hashlib.sha256(archive.read(internal)).hexdigest(), record["sha256"])

    def test_dirty_and_untracked_bytes_do_not_enter_exact_commit_archive(self):
        pristine = self.build()
        (self.repo / "README.md").write_text("Local-only change.", encoding="utf-8")
        (self.repo / "private.log").write_text("Synthetic private fixture.", encoding="utf-8")
        self.assertEqual(self.build(), pristine)

    def test_extra_tracked_payload_is_rejected(self):
        (self.repo / "runtime.exe").write_bytes(b"MZ\0FIXTURE")
        changed = self.commit()
        with self.assertRaisesRegex(ValueError, "1 extra tracked"):
            self.build(changed)

    def test_missing_required_source_is_rejected(self):
        (self.repo / "README.md").unlink()
        changed = self.commit()
        with self.assertRaisesRegex(ValueError, "1 required paths missing"):
            self.build(changed)

    def test_symlink_or_embedded_binary_is_rejected(self):
        name = self.repo / "README.md"
        name.unlink()
        name.symlink_to("LICENSE")
        changed = self.commit()
        with self.assertRaisesRegex(ValueError, "regular tracked file"):
            self.build(changed)
        name.unlink()
        name.write_bytes(b"MZ\0FIXTURE")
        changed = self.commit()
        with self.assertRaisesRegex(ValueError, "found NUL"):
            self.build(changed)

    def test_absolute_private_path_in_allowed_text_is_rejected(self):
        fake_path = "/".join(("", "home", "someone", "secret"))
        (self.repo / "README.md").write_text(fake_path, encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "concrete local paths"):
            self.build(self.commit())

    def test_stable_artifact_requires_wrapper_files(self):
        with self.assertRaisesRegex(ValueError, "required paths missing"):
            self.build(prototype=False)
        extra = set(packager.STABLE_FILES) - set(packager.BASE_FILES)
        for name in extra:
            file = self.repo / name
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_text(f"Local fixture for {name}\n", encoding="utf-8")
        changed = self.commit()
        result = self.build(changed, prototype=False)
        self.assertIn("ScarLight-11.19.2-linux-source.zip", result)

    def test_stable_repo_only_ci_allowed_but_not_in_zip(self):
        for name in set(packager.STABLE_FILES) - set(packager.BASE_FILES) | set(packager.STABLE_REPO_ONLY):
            file = self.repo / name
            file.parent.mkdir(exist_ok=True, parents=True)
            file.write_text("Synthetic source file.\n", encoding="utf-8")
        changed = self.commit()
        result = self.build(changed, prototype=False)
        with ZipFile(io.BytesIO(result["ScarLight-11.19.2-linux-source.zip"])) as archive:
            self.assertFalse(any("/.github/" in path for path in archive.namelist()))
            self.assertFalse(any(path.endswith("/patches/vodka-0.8.1-warm-manifest-miss.patch") for path in archive.namelist()))
        other = self.repo / ".github" / "workflows" / "unexpected.yml"
        other.write_text("Synthetic unreviewed workflow.\n", encoding="utf-8")
        with self.assertRaisesRegex(ValueError, "1 extra tracked"):
            self.build(self.commit(), prototype=False)

    def test_real_packager_and_tests_are_allowed_source_text(self):
        for name in ("package_release.py", "test_package_release.py"):
            packager.validate_text(name, Path(__file__).with_name(name).read_bytes())

    def test_cli_writes_and_verifies_but_refuses_overwrite_or_tampering(self):
        self.assertEqual(self.cli(), 0)
        self.assertEqual(self.cli("--verify"), 0)
        with self.assertRaises(SystemExit):
            self.cli()
        (self.out / "SHA256SUMS.txt").write_text("bad", encoding="utf-8")
        with self.assertRaises(SystemExit):
            self.cli("--verify")

    def test_standalone_archive_verifier_needs_no_git_checkout(self):
        self.assertEqual(self.cli(), 0)
        sha, name, commit = packager.verify_asset(self.out, prototype=True)
        self.assertEqual(commit, self.base)
        self.assertEqual(sha, hashlib.sha256((self.out / name).read_bytes()).hexdigest())
        with self.assertRaisesRegex(ValueError, "source commit does not match"):
            packager.verify_asset(self.out, prototype=True, expected_commit="0" * 40)

    def test_recomputed_outer_sha_does_not_hide_member_error(self):
        self.assertEqual(self.cli(), 0)
        name = "ScarLight-11.19.2-prototype-linux-source.zip"
        path = self.out / name
        buf = io.BytesIO()
        with ZipFile(path) as original, ZipFile(buf, "w") as corrupted:
            for info in original.infolist():
                data = original.read(info)
                if info.filename.endswith("/README.md"):
                    data += b"Changed after packaging.\n"
                corrupted.writestr(info, data)
        path.write_bytes(buf.getvalue())
        (self.out / packager.CHECKSUM_NAME).write_text(
            f"{hashlib.sha256(buf.getvalue()).hexdigest()}  {name}\n", encoding="ascii",
        )
        with self.assertRaisesRegex(ValueError, "manifest does not match"):
            packager.verify_asset(self.out, prototype=True)

    def test_cli_refuses_output_inside_source_and_does_not_follow_symlink(self):
        with self.assertRaises(SystemExit):
            self.cli(out=self.repo)
        protected = self.root / "original.txt"
        protected.write_text("unchanged", encoding="utf-8")
        (self.out / "SHA256SUMS.txt").symlink_to(protected)
        with self.assertRaises(SystemExit):
            self.cli()
        self.assertEqual(protected.read_text(encoding="utf-8"), "unchanged")

    def test_branch_or_revision_expression_is_rejected(self):
        for non_exact in ("HEAD", self.base[:7], self.base + "^{commit}"):
            with self.subTest(non_exact=non_exact), self.assertRaisesRegex(ValueError, "exact 40"):
                self.build(non_exact)


if __name__ == "__main__":
    unittest.main()
