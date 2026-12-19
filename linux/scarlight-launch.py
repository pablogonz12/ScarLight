#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Select a ScarLight profile and hand an existing VODKA command to its Linux runner."""

import argparse
import json
import os
from pathlib import Path
import socket
import stat
import struct
import subprocess
import sys
import tempfile
import time


PRESETS = ("auto", "4k", "1440p", "safe")
CONSOLES = ("series-s", "series-x")
PROFILE_KEYS = {
    "LARP_RESOLUTION", "LARP_FRAME_RATE", "LARP_UPSCALER", "LARP_UPSCALER_SCALE",
    "LARP_FRAME_GENERATOR", "LARP_FRAME_GENERATION",
}


def core_indices(argv):
    return [
        i for i in range(len(argv) - 1)
        if argv[i].replace("\\", "/").rsplit("/", 1)[-1].lower() == "vodka.exe"
        and argv[i + 1] == "run"
    ]


def runtime_argv(argv, console):
    """Change only the typed VODKA --console option before the title delimiter."""
    matches = core_indices(argv)
    if len(matches) != 1:
        raise ValueError("expected exactly one vodka.exe run command")
    start = matches[0] + 2
    if start >= len(argv) or not argv[start] or argv[start].startswith("-"):
        raise ValueError("the VODKA command must give the local title path after run")

    # Steam's launch wrapper can have its own earlier separator.
    try:
        split = argv.index("--", start + 1)
    except ValueError:
        split = len(argv)
    runtime = argv[start + 1:split]
    if runtime.count("--execute") != 1:
        raise ValueError("the existing runtime arguments must contain one --execute")

    out, seen, index = [], False, 0
    while index < len(runtime):
        token = runtime[index]
        index += 1
        if token == "--console" or token.startswith("--console="):
            if seen:
                raise ValueError("duplicate VODKA --console option")
            seen = True
            if token == "--console":
                if index == len(runtime):
                    raise ValueError("missing VODKA --console value")
                old = runtime[index]
                index += 1
            else:
                old = token.partition("=")[2]
            if old not in CONSOLES:
                raise ValueError("invalid VODKA --console value")
        else:
            out.append(token)
    return [*argv[:start + 1], *out, "--console", console, *argv[split:]]


def gamescope_session(env, argv):
    markers = ("XDG_SESSION_DESKTOP", "XDG_CURRENT_DESKTOP", "WAYLAND_DISPLAY")
    if any("gamescope" in env.get(key, "").lower() for key in markers):
        return True
    if env.get("GAMESCOPE_WAYLAND_DISPLAY") or env.get("GAMESCOPE_XWAYLAND_DISPLAY"):
        return True
    positions = core_indices(argv)
    return any(Path(word).name == "gamescope" for word in argv[:positions[0]]) if positions else False


def niri_socket_path(env):
    uid = os.geteuid()
    base = Path(env.get("XDG_RUNTIME_DIR") or f"/run/user/{uid}")
    if not base.is_absolute() or base.stat().st_uid != uid:
        return None
    explicit = env.get("NIRI_SOCKET")
    if explicit:
        candidates = [Path(explicit)]
    elif "niri" in env.get("XDG_CURRENT_DESKTOP", "").lower():
        candidates = list(base.glob("niri.wayland-*.sock"))
    else:
        return None

    known = []
    for path in candidates:
        try:
            if path.is_absolute() and path.parent.resolve() == base.resolve():
                info = path.lstat()
                if stat.S_ISSOCK(info.st_mode) and info.st_uid == uid:
                    known.append(path)
        except OSError:
            pass
    return known[0] if len(known) == 1 else None


def niri_physical_mode(env):
    """Ask Niri only for its focused output's current physical mode."""
    try:
        path = niri_socket_path(env)
        if path is None:
            return None
        deadline = time.monotonic() + 0.75
        with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as conn:
            conn.settimeout(0.75)
            conn.connect(str(path))
            _, uid, _ = struct.unpack("3i", conn.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
            if uid != os.geteuid():
                return None
            conn.sendall(b'"FocusedOutput"\n')
            reply = bytearray()
            while b"\n" not in reply:
                remaining = deadline - time.monotonic()
                if remaining <= 0 or len(reply) >= 65536:
                    return None
                conn.settimeout(remaining)
                part = conn.recv(min(4096, 65536 - len(reply)))
                if not part:
                    return None
                reply.extend(part)

        output = json.loads(reply.split(b"\n", 1)[0])["Ok"]["FocusedOutput"]
        index = output["current_mode"]
        modes = output["modes"]
        if type(index) is not int or not isinstance(modes, list) or not 0 <= index < len(modes):
            return None
        mode = modes[index]
        size = (mode["width"], mode["height"])
        if not all(type(side) is int and 100 <= side <= 16384 for side in size):
            return None
        return f"{size[0]}x{size[1]}"
    except (OSError, ValueError, TypeError, KeyError, RecursionError):
        return None


def pick_target(args, command, env):
    if args.profile != "auto":
        return args.target_mode, "explicit-profile"
    if args.target_mode:
        return args.target_mode, "explicit-physical-target"
    if args.session == "gamescope" or gamescope_session(env, command):
        # A virtual/nested mode is not evidence of the actual display.
        return None, "gamescope-output-unverified"
    mode = niri_physical_mode(env)
    if mode is None:
        return None, "physical-output-unknown"
    return mode, "niri-focused-physical"


def settings_for(args, mode):
    helper = Path(__file__).with_name("scarlight-profile.py").resolve()
    cmd = [sys.executable, "-I", "-S", "-B", str(helper), "--profile", args.profile]
    if mode:
        cmd.extend(["--display", mode])
    if args.frame_generation:
        cmd.extend(["--frame-generation", args.frame_generation])
    result = subprocess.run(cmd, capture_output=True, text=True, timeout=5, check=False)
    if result.returncode != 0:
        raise ValueError("profile generator rejected the target mode or frame generation")
    settings = json.loads(result.stdout)
    if (
        settings.get("schema") != 1 or settings.get("upstream") != "v0.8.1"
        or settings.get("profile") not in PRESETS[1:]
        or settings.get("args") not in [["--console", mode] for mode in CONSOLES]
        or not isinstance(settings.get("env"), dict)
        or settings["env"].keys() != PROFILE_KEYS
        or not all(isinstance(value, str) for value in settings["env"].values())
    ):
        raise ValueError("unexpected profile generator output")
    return settings


def sparse_maps_plan(plan, arms, inherited):
    """Select one opt-in v0.8.1 trial; the normal path must not alter this quirk."""
    if not arms:
        return plan
    if len(arms) != 1:
        raise ValueError("select one --radv-sparse-maps arm per launch")
    if (plan["upstream"] != "v0.8.1" or plan["profile"] != "4k"
            or plan["env"]["LARP_FRAME_GENERATION"] != "off"):
        raise ValueError("the RADV sparse-map trial needs the v0.8.1 4k profile and frame generation off")
    key = "LARP_TILES_AFTER_COPIES"
    if key in inherited:
        raise ValueError("the sparse-map trial conflicts with an inherited " + key)
    # This is an existing VODKA runtime-only setting, not a shader option.
    # Record the request, not a claim about the child GPU or measured ordering.
    value = {"ordered": "1", "relaxed": "0"}[arms[0]]
    return {**plan, "env": {**plan["env"], key: value}}


def windows_log_path(env, destination):
    # Existing Steam prefixes expose Z: via dosdevices. Never assume a mapping
    # when prefix creation has not happened or the sandbox has a different root.
    compat = Path(env.get("STEAM_COMPAT_DATA_PATH", ""))
    mapping = compat / "pfx/dosdevices/z:"
    try:
        if compat.is_absolute() and mapping.is_symlink() and mapping.resolve(strict=True) == Path("/"):
            host = str(destination)
            if not any(char in host for char in "\\:\n\r"):
                return "Z:" + host.replace("/", "\\")
    except (OSError, RuntimeError):
        pass
    return ""


def session_dir(root_override, profile):
    state_home = Path(os.environ.get("XDG_STATE_HOME", ""))
    if not state_home.is_absolute():
        state_home = Path.home() / ".local/state"
    root = Path(root_override) if root_override else state_home / "scarlight/runs"
    if not root.is_absolute():
        raise ValueError("the log root must be an absolute Linux path")
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    info = root.lstat()
    if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o022:
        raise ValueError("the log root must be your non-shared directory, not a symlink")
    return Path(tempfile.mkdtemp(prefix=profile + "-", dir=root))


def start_runner(argv, plan, log_root):
    env = os.environ.copy()
    env.update(plan["env"])
    run = session_dir(log_root, plan["profile"])
    # Empty tells VODKA not to write to any previously inherited shared path.
    env["LARP_LOG_FILE"] = windows_log_path(env, run / "vodka.log")
    with (run / "selection.json").open("x", encoding="utf-8") as file:
        json.dump({**plan, "runtime_log_mapped": bool(env["LARP_LOG_FILE"])}, file, indent=2)
        file.write("\n")
    print(f"ScarLight: {plan['profile']} ({plan['source']}); logs: {run}", file=sys.stderr, flush=True)
    with (run / "runner.log").open("xb", buffering=0) as log:
        os.dup2(log.fileno(), sys.stdout.fileno())
        os.dup2(log.fileno(), sys.stderr.fileno())
        os.execvpe(argv[0], argv, env)


def cli(argv):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--profile", default="auto", choices=PRESETS)
    parser.add_argument("--target-mode", metavar="WIDTHxHEIGHT", help="known physical output mode")
    parser.add_argument("--session", default="auto", choices=("auto", "gamescope"))
    parser.add_argument("--frame-generation", choices=("off", "2x"))
    parser.add_argument("--tested-4k-policy", action="store_true",
                        help="use the tested physical-4K RADV policy on confirmed RADV setups")
    parser.add_argument("--radv-sparse-maps", choices=("ordered", "relaxed"), action="append",
                        help="opt-in 4k RADV / VODKA v0.8.1 experiment; normal launches leave the setting untouched")
    parser.add_argument("--log-root", metavar="DIR")
    parser.add_argument("--preview", action="store_true", help="print the decision without starting a runner")
    split = argv.index("--") if "--" in argv else len(argv)
    args = parser.parse_args(argv[:split])
    command = argv[split + 1:]
    if not command and not args.preview:
        parser.error("provide trusted runner arguments after --, or use --preview")

    try:
        mode, source = pick_target(args, command, os.environ)
        plan = {**settings_for(args, mode), "source": source, "physical_mode": mode}
        if args.tested_4k_policy and args.radv_sparse_maps:
            raise ValueError("the tested policy and explicit sparse map arms are mutually exclusive")
        arms = args.radv_sparse_maps
        if args.tested_4k_policy and mode == "3840x2160" and plan["profile"] == "4k":
            # The played Steam wrapper takes exactly this arm for the physical TV.
            # sparse_maps_plan also enforces the pin, FG off and no inherited override.
            arms = ["relaxed"]
        plan = sparse_maps_plan(plan, arms, os.environ)
        launch = runtime_argv(command, plan["args"][1]) if command else []
        if args.preview:
            print(json.dumps(plan, indent=2))
            return 0
        start_runner(launch, plan, args.log_root)
    except (ValueError, KeyError, TypeError, subprocess.SubprocessError) as error:
        parser.error(str(error))
    except OSError as error:
        print(f"ScarLight: could not prepare or start the runner: {error.strerror}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    sys.exit(cli(sys.argv[1:]))
