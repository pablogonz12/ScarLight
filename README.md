# ScarLight Linux Profiles

This source-only ScarLight migration candidate provides graphics profiles for a
separately installed, authorized VODKA v0.7.6 runtime on Linux. It is not a native
port, a fork hosted here, or an official VODKA release. It does not include VODKA
sources, executable files, drivers, shaders or title data. Earlier ScarLight
history is preserved in the legacy branch. This is a review candidate for
ScarLight 11.19.1, not a stable release or an installer.

- **4K TV:** 3840×2160 output, FSR scale 0.5, 60 FPS cap setting, generation off.
- **1440p monitor:** 2560×1440 output, FSR scale 0.75, 60 FPS cap setting, FSR 2×.
- **Unknown or smaller output:** 1920×1080 with generation off.

The profile helper only prints settings. The optional launch-time adapter can
select the focused physical mode in Niri and pass the profile to the existing
Steam command. In an ambiguous session it defaults to 1080p with generation off.
Use an explicit profile or supply a verified physical output size as needed. At 150% scaling, pass
3840×2160 for a 4K monitor even if the desktop reports 2560×1440 logical pixels.
A virtual 1080p Gamescope output does not prove which monitor is active; use an
explicit 1440p override when the outer target is known. When two active outputs
are ambiguous, omit the output size. Do not select the largest by default.

~~~sh
python3 -B linux/scarlight-profile.py --display 3840x2160
python3 -B linux/scarlight-profile.py --profile 1440p --format shell
python3 -B linux/scarlight-launch.py --preview
python3 -B -m unittest discover -s linux
~~~

[Launch adapter](linux/LAUNCH.md) · [Selector options](linux/PROFILE.md) · [Steam/Proton compatibility guide](linux/LINUX-STEAM.md) · [Upstream and license](UPSTREAM.md)

Offline tests verify the emitted settings. A separate live Steam check should
switch 4K → 1440p → 4K and confirm actual output, render scale, generation state,
controller input and clean exit on each launch. This candidate makes no FPS or
end-to-end compatibility guarantee.
