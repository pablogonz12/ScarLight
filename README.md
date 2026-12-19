# ScarLight

ScarLight is an independent, open-source Linux compatibility project for software built for Xbox Series. It focuses on making a locally supplied, authorized runtime usable through Steam on Linux: predictable launch settings, display profiles, reproducible diagnostics, and clear boundaries around what has actually been tested. It is not a native PC port or a claim of compatibility with the whole Xbox Series catalog.

[Releases](https://github.com/pablogonz12/ScarLight/releases) · [Current Steam setup](https://github.com/pablogonz12/ScarLight/blob/v11.19.2/linux/LINUX-STEAM.md) · [Report an issue](https://github.com/pablogonz12/ScarLight/issues) · [Credits](CREDITS.md)

## What ScarLight does

| Component | Role |
| --- | --- |
| **ScarLight** | Selects launch profiles, passes settings to the runtime, and optionally keeps a separate diagnostic log for each launch. |
| **VODKA** | Supplies the Xbox Series compatibility runtime. The public ScarLight release expects a separately installed copy. |
| **GE-Proton / vkd3d-proton** | Supply the Windows environment on Linux and translate Direct3D 12 graphics calls to Vulkan. |
| **Steam** | Manages launching and the chosen compatibility tool. ScarLight's public adapter does not create shortcuts or change display modes. |

The [legacy branch](https://github.com/pablogonz12/ScarLight/tree/legacy) preserves the earlier, VIctory-derived implementation. Its [architecture notes](https://github.com/pablogonz12/ScarLight/blob/legacy/docs/architecture.md) cover the historical runtime design. They are not installation instructions for current `main`.

## Start here

**Latest source release: [ScarLight 11.19.2](https://github.com/pablogonz12/ScarLight/releases/tag/v11.19.2)** · [Tagged source](https://github.com/pablogonz12/ScarLight/tree/v11.19.2) · [Build and rollback notes](https://github.com/pablogonz12/ScarLight/blob/v11.19.2/linux/VODKA-0.8.1.md)

- **Already playing through Steam?** Keep your existing entry, Proton prefix and saves. The download is source-only: unpacking it does not upgrade the running game.
- **Building the update?** Verify the archive using the release checksums, then follow the tagged build notes. They pin [VODKA 0.8.1](https://github.com/skuza-oss/vodka/releases/tag/v0.8.1) and explain the ScarLight binding optimization, dependencies and rollback. See the [tagged Steam setup guide](https://github.com/pablogonz12/ScarLight/blob/v11.19.2/linux/LINUX-STEAM.md).
- **Checking a profile?** From the root of the tagged source, the following prints settings without launching anything or modifying Steam:

```sh
python3 -B linux/scarlight-profile.py --profile 4k --format shell
```

## Validation and current development

| Configuration | Evidence |
| --- | --- |
| **4K TV reference** | GE-Proton11-19, Radeon RX 9070 XT, Series X preset, FSR 4.1.2 from 1920×1088 to 3840×2160, VSync at 60 Hz and frame generation off. The refresh target is not a promise of locked 60 FPS. |
| **1440p profile** | Experimental. Portable profiles default to frame generation off; 2× is opt-in. The public package does not reproduce the test machine's automatic display switching. |
| **Earlier profile** | [ScarLight 11.19.1](https://github.com/pablogonz12/ScarLight/releases/tag/v11.19.1) documents the historical VODKA 0.7.6 setup. Use the tagged 11.19.2 guide for 0.8.1. |

See the [release notes](https://github.com/pablogonz12/ScarLight/releases/tag/v11.19.2) for the scope of source, package and smoke checks. They do not establish an FPS uplift versus the previous release, long-session stability, or equivalent results on other GPUs, compositors or Steam Deck.

## Debugging and contributing

Check [existing issues and pull requests](https://github.com/pablogonz12/ScarLight/issues) before opening a report. Include exact ScarLight, VODKA, Proton, GPU and driver versions, the Steam session type, display mode, and a short set of reproducible steps. For performance comparisons, use the same saved starting point, route, internal and output resolutions, and warmed caches. Report frame times and stutters alongside duration-weighted rendered FPS. Keep generated frames, first-launch shader compilation, and background intervals separate. Record the runtime version from its startup log if a launcher label disagrees. Share only redacted log excerpts, not saves, full logs with private paths, or game/runtime files.

For a pull request, keep each change focused, say what was verified on real hardware versus with offline fixtures, and document what would justify enabling it by default. See the [CI workflow](.github/workflows/scarlight-linux-ci.yml) for the public project's offline checks.

## Upstream, credits and distribution

The project's own code is [GPL-3.0-or-later](LICENSE). See [upstream details](https://github.com/pablogonz12/ScarLight/blob/v11.19.2/UPSTREAM.md) and [credits](CREDITS.md) for VODKA, VIctory, GE-Proton, vkd3d-proton, and other contributors. ScarLight does not distribute VODKA or Proton in the public package, game data or executables, SDK material, or vendor libraries. Use only inputs you have permission to use in your environment. This project is independent and is not affiliated with Xbox, Valve, or the game publishers.
