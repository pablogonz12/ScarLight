# ScarLight launch-time profile adapter (experimental, Linux)

This optional adapter selects graphics settings for the external VODKA v0.8.1
core with the sibling profile generator. It uses Python 3.8+ and the standard
library. It never downloads software, changes a display mode, picks a GPU driver,
installs a Steam entry, or modifies a Wine prefix or game files.

Preview without running VODKA:

~~~sh
python3 -B linux/scarlight-launch.py --preview
python3 -B linux/scarlight-launch.py --preview --session gamescope --target-mode 2560x1440
python3 -B linux/scarlight-launch.py --preview --profile 4k
~~~

An explicit profile wins. Otherwise a confirmed physical target supplied by the
caller wins. In Niri, the adapter asks the known local IPC socket for the focused
output and uses the indexed physical mode, not the scaled desktop dimensions.
A launch may still land on a different monitor due to compositor/window rules.
If the adapter can't identify a single trusted IPC socket or a focused mode, it
does not select the largest display. It falls back to 1080p with generation off.

Gamescope can present virtual dimensions. The adapter does not treat them as
physical evidence or fall through to Niri's focus in a known Gamescope session.
If the session is not detected, pass --session gamescope. Use --target-mode only
when an outer physical target is independently known, or use --profile explicitly.
Switching profiles requires a new launch.

## Separate Steam trial, not an installer

Leave the working entries unchanged. In a separate non-Steam shortcut, let Steam
run the trusted local Windows VODKA executable under Proton. If its existing
command structure is the documented VODKA core CLI, an example launch-options
shape is:

~~~text
/usr/bin/python3 -B "/path/to/scarlight/linux/scarlight-launch.py" -- %command% run 'Z:\path\to\authorized-local-title.exe' --execute
~~~

Use the title's actual Windows path as mapped by the chosen Proton prefix;
Z: is only an example. The adapter consumes its own arguments before the first separator. It requires a
single existing vodka.exe run command with --execute before any title-argument
separator. It replaces or inserts the console preset in VODKA's arguments and
preserves the original runner, other arguments and title arguments as separate
tokens. It does not evaluate a shell string or add execution to a bind-only
command. The existing runner remains responsible for exit status, runtime
dependencies, the working directory, its prefix and access to the authorized
local runtime. If Steam's actual command shape is incompatible, keep using the
manual entries.

The adapter gives each launch a separate private folder under the user's XDG
state directory (or an absolute --log-root). Each folder contains selection.json
and runner.log. When the existing Steam prefix's Z: links to the host root, the
adapter also requests a distinct vodka.log through that mapping. A nested runtime
may still not expose the path; raw runner output remains separate. It does not
reuse an inherited shared VODKA log path. Logs can contain private paths: don't
share them without reviewing them. Preview creates no directories or logs.

## QA boundary

~~~sh
python3 -I -S -B linux/test_scarlight_launch.py -v
~~~

Tests use a synthetic focused-output IPC reply and a fake native runner. They
validate selection, token boundaries, child exit, and isolated launch receipts.
They do not prove GPU rendering, FSR availability, saved runtime settings,
controller behavior, or Steam/Gamescope integration. Check the real Steam
4K → 1440p → 4K round trip under an isolated trial before replacing any working setup.

References: [Niri IPC](https://github.com/niri-wm/niri/blob/main/niri-ipc/src/lib.rs) ·
[Gamescope output vs. virtual mode](https://github.com/ValveSoftware/gamescope) ·
[Upstream VODKA Linux guide](https://github.com/skuza-oss/vodka/blob/v0.8.1/linux/README.md).
