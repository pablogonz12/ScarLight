# ScarLight Linux Profiles

This source-only ScarLight migration candidate provides graphics profiles for a
separately installed, authorized VODKA v0.7.6 runtime on Linux. It is not a native
port, a fork hosted here, or an official VODKA release. It does not include VODKA
sources, executable files, drivers, shaders or title data. Earlier ScarLight
history remains in the parent commits; this candidate does not change any branch
on GitHub or touch live installations.

- **4K TV:** 3840×2160 output, FSR scale 0.5, 60 FPS cap setting, generation off.
- **1440p monitor:** 2560×1440 output, FSR scale 0.75, 60 FPS cap setting, FSR 2×.
- **Unknown or smaller output:** 1920×1080 with generation off.

The Python helper only prints settings. Use its explicit profile or have the
caller supply one verified physical output size. At 150% scaling, pass
3840×2160 for a 4K monitor even if the desktop reports 2560×1440 logical pixels.
A virtual 1080p Gamescope output does not prove which monitor is active; use an
explicit 1440p override when the outer target is known. When two active outputs
are ambiguous, omit the output size. Do not select the largest by default.

~~~sh
python3 -B linux/scarlight-profile.py --display 3840x2160
python3 -B linux/scarlight-profile.py --profile 1440p --format shell
python3 -B linux/test_scarlight_profile.py -v
~~~

[Selector options](linux/PROFILE.md) · [Steam/Proton compatibility guide](linux/LINUX-STEAM.md) · [Upstream and license](UPSTREAM.md)

Offline tests verify the emitted settings. A separate live Steam check should
switch 4K → 1440p → 4K and confirm actual output, render scale, generation state,
controller input and clean exit on each launch. This candidate makes no FPS or
end-to-end compatibility guarantee.
