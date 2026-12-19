# ScarLight 11.19.3

ScarLight is a Linux/Steam compatibility project based on [VODKA 0.8.1](https://github.com/skuza-oss/vodka/releases/tag/v0.8.1), tested with GE-Proton11-19, Mesa RADV and an RX 9070 XT. This is the player-approved **Performance** configuration. A 4K **output** is not a native 4K render; Balanced is a separate quality experiment, not part of this recommendation.

## What changed since 11.19.2

The same upstream runtime and binding optimization remain. Four new source changes skip redundant work on a warm manifest miss, avoid ranking a sole eligible recording, update only affected buffer-view watches, and avoid copying ranges unnecessarily on flight completion. The fifth change selects a different sparse texture mapping policy on the tested physical 4K, no-frame-generation RADV path. Controls and limits are in [the launch guide](linux/LAUNCH.md).

- [Build exactly the source that was played, and see what the test did and did not show](linux/VODKA-0.8.1.md).
- [Steam setup](linux/LINUX-STEAM.md) · [Display profiles](linux/PROFILE.md) · [Upstream, credits and license](UPSTREAM.md).
- [Stable source download](https://github.com/pablogonz12/ScarLight/releases/tag/v11.19.3) · [Legacy implementation](https://github.com/pablogonz12/ScarLight/tree/legacy).

The download contains source, tests and documentation only. Bring your own authorized runtime dependencies and game installation. Game binaries, vendor SDKs, shaders, captures, saves, and machine-local launchers are not distributed. The portable launcher does not automatically alter any Steam entry or save.
