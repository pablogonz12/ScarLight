# ScarLight 11.19.1

ScarLight is a small Linux/Steam compatibility layer for a separately installed,
authorized [VODKA v0.7.6](https://github.com/skuza-oss/vodka/releases/tag/v0.7.6)
runtime. It does not redistribute the runtime, game content, vendor libraries
or drivers. The original implementation is maintained on [legacy](https://github.com/pablogonz12/ScarLight/tree/legacy).

## Stable profile: 4K TV, no frame generation

This is the manual Steam/Proton route tested in play on a Radeon RX 9070 XT
with GE-Proton11-19: Series X, FSR 4.1.2, 3840×2160 output from a
1920×1088 context, and a 60 FPS cap with frame generation **off**. A cap
is not a guarantee of 60 FPS in every scene. The tested session used Steam
directly; it did not use the experimental Auto adapter.

Keep a working Steam entry if you already have one. For a fresh one, target
the local VODKA executable under Proton, leave its runtime dependencies in
your existing installation, and use the explicit 4K profile. This command
prints the settings without launching anything:

~~~sh
python3 -B linux/scarlight-profile.py --profile 4k --format shell
~~~

[Steam setup](linux/LINUX-STEAM.md) · [Profile settings](linux/PROFILE.md) · [Upstream and license](UPSTREAM.md)

## Experimental options

1440p with FSR ×2 and the optional [Auto launch adapter](linux/LAUNCH.md)
are not part of the stable play-tested path. Their settings and launch
isolation pass offline fixtures, but 1440p, Auto and Gamescope have not
been qualified in a real Steam session on both displays. Auto stays opt-in
and does not modify existing Steam shortcuts or display modes.
