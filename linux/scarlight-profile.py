#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Print a ScarLight graphics profile for the external VODKA v0.8.1 CLI."""

import argparse
import json
import re
import shlex
from typing import NamedTuple


class Profile(NamedTuple):
    resolution: str
    scale: str
    frame_generation: str
    console: str


PROFILES = {
    "4k": Profile("3840x2160", "0.5", "off", "series-x"),
    "1440p": Profile("2560x1440", "0.75", "off", "series-s"),
    "safe": Profile("1920x1080", "0.75", "off", "series-s"),
}


def display_mode(value):
    """Parse physical output pixels, not a desktop's logical window size."""
    if re.fullmatch(r"[1-9][0-9]{2,4}x[1-9][0-9]{2,4}", value):
        width, height = map(int, value.split("x"))
        if max(width, height) <= 16384:
            return width, height
    raise argparse.ArgumentTypeError("expected physical pixels WIDTHxHEIGHT")


def choose_profile(version, display):
    if version != "auto":
        return version, "explicit"
    if display is None:
        return "safe", "no-output-mode"
    width, height = display
    if width >= 3840 and height >= 2160:
        return "4k", "output-mode"
    if width >= 2560 and height >= 1440:
        return "1440p", "output-mode"
    return "safe", "output-below-1440p"


def main(argv=None):
    cli = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    cli.add_argument("--profile", choices=("auto", *PROFILES), default="auto")
    cli.add_argument("--display", type=display_mode, metavar="WIDTHxHEIGHT")
    cli.add_argument("--frame-generation", choices=("off", "2x"))
    cli.add_argument("--format", choices=("json", "shell"), default="json")
    args = cli.parse_args(argv)
    name, reason = choose_profile(args.profile, args.display)
    profile = PROFILES[name]
    if name == "safe" and args.frame_generation == "2x":
        cli.error("2x requires a detected or explicit 1440p/4k profile")
    generation = args.frame_generation or profile.frame_generation
    env = {
        "LARP_RESOLUTION": profile.resolution,
        "LARP_FRAME_RATE": "60",
        "LARP_UPSCALER": "fsr",
        "LARP_UPSCALER_SCALE": profile.scale,
        "LARP_FRAME_GENERATOR": "fsr",
        "LARP_FRAME_GENERATION": generation,
    }
    options = ["--console", profile.console]
    if args.format == "json":
        print(json.dumps({
            "schema": 1,
            "upstream": "v0.8.1",
            "profile": name,
            "reason": reason,
            "env": env,
            "args": options,
        }, indent=2))
    else:
        print(f"# VODKA v0.8.1 arguments: {shlex.join(options)}")
        for key, value in env.items():
            print(f"export {key}={shlex.quote(value)}")


if __name__ == "__main__":
    main()
