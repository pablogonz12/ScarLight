#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Report an app-local d3dcompiler_47.dll hint without launching ScarLight."""

import argparse
import os
from pathlib import Path
import stat
import sys


MODULE = "d3dcompiler_47"
DLL = MODULE + ".dll"


def native_only(overrides):
    """Recognize the documented bare WINEDLLOVERRIDES entry, not Wine load order."""
    order = None
    for entry in overrides.split(";"):
        modules, equals, value = entry.partition("=")
        if equals and any(
            name.strip().lower() in (MODULE, DLL) for name in modules.split(",")
        ):
            order = value.strip().lower()
    return order in ("n", "native")


def has_app_local_file(directory):
    for candidate in directory.iterdir():
        if candidate.name.lower() != DLL:
            continue
        try:
            if stat.S_ISREG(candidate.stat().st_mode):
                return True
        except FileNotFoundError:
            continue  # A dangling symlink does not supply a file.
    return False


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=__doc__,
        epilog="This advisory check does not inspect Steam, Wine prefixes, "
        "Wine's effective DLL search order, or the DLL contents.",
        allow_abbrev=False,
    )
    parser.add_argument(
        "--runtime-exe", required=True, type=Path, metavar="ABSOLUTE-LINUX-PATH",
        help="Steam Target (the Windows runtime executable, not the game argument)",
    )
    parser.add_argument(
        "--dll-overrides", metavar="VALUE",
        default=os.environ.get("WINEDLLOVERRIDES", ""),
        help="the value from the Steam entry, or this process's WINEDLLOVERRIDES "
        "if omitted (Steam launch settings are not read)",
    )
    args = parser.parse_args(argv)
    try:
        if not args.runtime_exe.is_absolute() or not args.runtime_exe.is_file():
            parser.error("--runtime-exe must name an existing file by absolute Linux path")

        if not native_only(args.dll_overrides):
            print("No recognized bare native-only d3dcompiler_47 override; DLL not checked.")
        elif has_app_local_file(args.runtime_exe.parent):
            print("App-local d3dcompiler_47.dll file found; loadability not checked.")
        else:
            print(
                "Warning: native-only d3dcompiler_47 was requested, but no app-local "
                "d3dcompiler_47.dll file was found. A compatible native DLL may still "
                "be available in the Wine prefix or on another loader search path. "
                "This is not a launch failure.",
                file=sys.stderr,
            )
    except OSError:
        parser.error("could not inspect the supplied runtime path")
    return 0


if __name__ == "__main__":
    sys.exit(main())
