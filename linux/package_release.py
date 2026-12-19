#!/usr/bin/env python3
"""Build or verify the source-only ScarLight 11.19.2 download, offline."""
# SPDX-License-Identifier: GPL-3.0-or-later
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
from zipfile import BadZipFile, ZIP_STORED, ZipFile, ZipInfo

VERSION = "11.19.2"
BASE_FILES = (
    "CREDITS.md",
    "LICENSE",
    "README.md",
    "UPSTREAM.md",
    "linux/LINUX-STEAM.md",
    "linux/PROFILE.md",
    "linux/scarlight-profile.py",
    "linux/test_scarlight_profile.py",
)
# These are explicit reviewed source paths, never inferred from the worktree.
STABLE_FILES = BASE_FILES + (
    "linux/LAUNCH.md",
    "linux/scarlight-launch.py",
    "linux/test_scarlight_launch.py",
    "linux/package_release.py",
    "linux/test_package_release.py",
    "patches/vodka-0.8.1-binding-needs.patch",
    "linux/VODKA-0.8.1.md",
)
STABLE_REPO_ONLY = (".github/workflows/scarlight-linux-ci.yml",)
# Reviewed preview is source only, never a member of the stable source ZIP.
STABLE_REPO_ONLY += ("patches/vodka-0.8.1-warm-manifest-miss.patch",)
MAX_SOURCE_BYTES = 256 * 1024
CHECKSUM_NAME = "SHA256SUMS.txt"
MANIFEST_NAME = "RELEASE.json"
PRIVATE_ROOT = re.compile(
    r"(?i)(?:[/\\](?:home|Users|mnt|tmp)[/\\])[^$<>{}`\n\s]"
)


def digest(payload):
    return hashlib.sha256(payload).hexdigest()


def git(repo, *args):
    env = dict(os.environ, GIT_NO_REPLACE_OBJECTS="1", GIT_OPTIONAL_LOCKS="0",
               GIT_NO_LAZY_FETCH="1")
    # Discard environment selectors that could silently override --repo.
    for key in ("GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_COMMON_DIR",
                "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES"):
        env.pop(key, None)
    return subprocess.check_output(
        ["git", "-C", str(repo), "--no-pager", *args], env=env,
        stderr=subprocess.PIPE,
    )


def source_tree(repo, commit, names, repo_only=()):
    if not re.fullmatch(r"[a-f0-9]{40}", commit):
        raise ValueError("use the exact 40-character lowercase Git commit SHA")
    if git(repo, "rev-parse", "--verify", f"{commit}^{{commit}}").decode().strip() != commit:
        raise ValueError("source must be a commit, not a tag object")
    tree = {}
    for entry in git(repo, "ls-tree", "-r", "-z", commit).split(b"\0"):
        if not entry:
            continue
        meta, name = entry.split(b"\t", 1)
        mode, kind, oid = meta.decode("ascii").split()
        tree[name] = (mode, kind, oid)

    expected = {name.encode("ascii") for name in names}
    missing = expected - tree.keys()
    optional = {name.encode("ascii") for name in repo_only}
    unexpected = tree.keys() - expected - optional
    # GitHub automatically generates source archives from the tagged tree.
    # Reject unexpected tracked entries there as well as in our own asset.
    if missing or unexpected:
        raise ValueError(
            f"commit does not match the reviewed tree: "
            f"{len(missing)} required paths missing, {len(unexpected)} extra tracked paths"
        )

    checked_names = sorted((*names, *(name for name in repo_only if name.encode("ascii") in tree)))
    for name in checked_names:
        mode, kind, oid = tree[name.encode("ascii")]
        if mode not in ("100644", "100755") or kind != "blob":
            raise ValueError(f"{name}: must be a regular tracked file, not a symlink or submodule")
        size = int(git(repo, "cat-file", "-s", oid))
        if not 0 < size <= MAX_SOURCE_BYTES:
            raise ValueError(f"{name}: unexpected file size")
        data = git(repo, "cat-file", "blob", oid)
        validate_text(name, data)
        if name in names:
            yield name, int(mode, 8), data


def validate_text(name, data):
    try:
        as_text = data.decode("utf-8")
    except UnicodeDecodeError as exc:
        raise ValueError(f"{name}: expected UTF-8 source text") from exc
    if "\0" in as_text:
        raise ValueError(f"{name}: expected source text, found NUL")
    if PRIVATE_ROOT.search(as_text):
        raise ValueError(f"{name}: replace concrete local paths with placeholders")


def release_spec(prototype):
    version = VERSION + ("-prototype" if prototype else "")
    filenames = BASE_FILES if prototype else STABLE_FILES
    return version, f"ScarLight-{version}-linux-source", filenames


def package(repo, commit, prototype=False):
    version, stem, filenames = release_spec(prototype)
    files = list(source_tree(repo, commit, filenames, () if prototype else STABLE_REPO_ONLY))
    manifest = json.dumps(
        {
            "files": [
                {"path": name, "sha256": digest(data), "mode": f"{mode & 0o777:04o}"}
                for name, mode, data in files
            ],
            "kind": "source-only",
            "source_commit": commit,
            "version": version,
        },
        indent=2, sort_keys=True,
    ).encode() + b"\n"
    buf = io.BytesIO()
    # Store instead of compressing for byte identity across zlib versions.
    # Git mtime, worktree ownership, host uid and wall clock are not inputs.
    with ZipFile(buf, "w", compression=ZIP_STORED) as archive:
        for name, mode, data in sorted(files + [(MANIFEST_NAME, 0o100644, manifest)]):
            info = ZipInfo(f"{stem}/{name}", date_time=(1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.external_attr = mode << 16
            archive.writestr(info, data, compress_type=ZIP_STORED)
    payload = buf.getvalue()
    zip_name = f"{stem}.zip"
    checksums = f"{digest(payload)}  {zip_name}\n".encode("ascii")
    return dict(((zip_name, payload), (CHECKSUM_NAME, checksums)))


def read_regular(path, max_bytes):
    if path.is_symlink() or not path.is_file() or path.stat().st_size > max_bytes:
        raise ValueError(f"{path.name}: missing or not the expected regular file")
    return path.read_bytes()


def verify_asset(out, prototype=False, expected_commit=None):
    """Check a downloaded ZIP without extracting or executing any member."""
    version, stem, filenames = release_spec(prototype)
    name = f"{stem}.zip"
    data = read_regular(out / name, MAX_SOURCE_BYTES * (len(filenames) + 1) + 64 * 1024)
    checksum = read_regular(out / CHECKSUM_NAME, 1024)
    sha = digest(data)
    if checksum != f"{sha}  {name}\n".encode("ascii"):
        raise ValueError("archive does not match SHA256SUMS.txt")
    with ZipFile(io.BytesIO(data), "r") as archive:
        members = sorted((*filenames, MANIFEST_NAME))
        if archive.namelist() != [f"{stem}/{member}" for member in members]:
            raise ValueError("unexpected archive member names or ordering")
        contents = {}
        modes = {}
        for member in members:
            info = archive.getinfo(f"{stem}/{member}")
            mode = info.external_attr >> 16
            if (info.create_system != 3 or mode not in (0o100644, 0o100755)
                    or info.date_time != (1980, 1, 1, 0, 0, 0)
                    or info.compress_type != ZIP_STORED
                    or not 0 < info.file_size <= MAX_SOURCE_BYTES
                    or info.compress_size != info.file_size
                    or info.flag_bits != 0
                    or info.extra or info.comment):
                raise ValueError(f"{member}: unexpected archive metadata")
            contents[member] = archive.read(info)
            modes[member] = f"{mode & 0o777:04o}"
            validate_text(member, contents[member])
    manifest = json.loads(contents[MANIFEST_NAME])
    if not isinstance(manifest, dict):
        raise ValueError("invalid archive manifest")
    commit = manifest.get("source_commit")
    if (not isinstance(commit, str) or not re.fullmatch(r"[a-f0-9]{40}", commit)
            or (expected_commit is not None and commit != expected_commit)):
        raise ValueError("archive's source commit does not match")
    expected = {
        "files": [
            {"path": member, "sha256": digest(contents[member]), "mode": modes[member]}
            for member in sorted(filenames)
        ],
        "kind": "source-only",
        "source_commit": commit,
        "version": version,
    }
    if (modes[MANIFEST_NAME] != "0644"
            or contents[MANIFEST_NAME] != json.dumps(expected, indent=2, sort_keys=True).encode() + b"\n"):
        raise ValueError("archive manifest does not match its members")
    return sha, name, commit


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--repo", type=Path)
    cli.add_argument("--commit")
    cli.add_argument("--out", required=True, type=Path, help="existing output directory outside the source checkout")
    cli.add_argument("--prototype", action="store_true", help="eight-file proof only; cannot produce the stable asset name")
    modes = cli.add_mutually_exclusive_group()
    modes.add_argument("--verify", action="store_true", help="rebuild from the exact checkout commit and compare")
    modes.add_argument("--verify-archive", action="store_true", help="check the archive and checksum offline without a checkout")
    args = cli.parse_args(argv)
    try:
        out = args.out.resolve(strict=True)
        if args.verify_archive:
            sha, name, commit = verify_asset(out, args.prototype, args.commit)
            print(f"{sha}  {name}\nSource commit: {commit}")
            return 0
        if args.repo is None or args.commit is None:
            raise ValueError("--repo and the full --commit are required to build or compare from Git")
        repo = args.repo.resolve(strict=True)
        worktree = Path(git(repo, "rev-parse", "--show-toplevel").decode().strip()).resolve()
        if not out.is_dir() or out.is_relative_to(worktree):
            raise ValueError("use an existing output directory outside the source checkout")
        results = package(repo, args.commit, args.prototype)
        if args.verify:
            verify_asset(out, args.prototype, args.commit)
            for name, data in results.items():
                if read_regular(out / name, len(data)) != data:
                    raise ValueError(f"{name}: does not match the exact source commit")
        else:
            if any(os.path.lexists(out / name) for name in results):
                raise ValueError("an output already exists; choose an empty output directory")
            for name, data in results.items():
                with (out / name).open("xb") as target:
                    target.write(data)
        for name, data in results.items():
            print(f"{digest(data)}  {name}")
    except (BadZipFile, OSError, ValueError, subprocess.CalledProcessError) as exc:
        cli.exit(1, f"ScarLight packaging: {exc}\n")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
