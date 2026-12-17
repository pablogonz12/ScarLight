# ScarLight

ScarLight is an independent, open-source Linux compatibility project for software built for Xbox Series. It focuses on making a locally supplied, authorized runtime usable through Steam on Linux: predictable launch settings, display profiles, reproducible diagnostics, and clear boundaries around what has actually been tested. It is not a native PC port or a claim of compatibility with the whole Xbox Series catalog.

[Releases](https://github.com/pablogonz12/ScarLight/releases) · [Steam setup](linux/LINUX-STEAM.md) · [Graphics profiles](linux/PROFILE.md) · [Report an issue](https://github.com/pablogonz12/ScarLight/issues) · [Credits](CREDITS.md)

## What ScarLight does

| Component | Role |
| --- | --- |
| **ScarLight** | Selects launch profiles, passes settings to the runtime, and optionally keeps a separate diagnostic log for each launch. |
| **VODKA** | Supplies the Xbox Series compatibility runtime. The public ScarLight release expects a separately installed copy. |
| **GE-Proton / vkd3d-proton** | Supply the Windows environment on Linux and translate Direct3D 12 graphics calls to Vulkan. |
| **Steam** | Manages launching and the chosen compatibility tool. ScarLight's public adapter does not create shortcuts or change display modes. |

The [legacy branch](https://github.com/pablogonz12/ScarLight/tree/legacy) preserves the earlier, VIctory-derived implementation. Its [architecture notes](https://github.com/pablogonz12/ScarLight/blob/legacy/docs/architecture.md) cover the historical runtime design. They are not installation instructions for current `main`.

## Start here: public release

Use [ScarLight v11.19.1](https://github.com/pablogonz12/ScarLight/releases/tag/v11.19.1) with a separate [VODKA v0.7.6](https://github.com/skuza-oss/vodka/releases/tag/v0.7.6) installation and [GE-Proton11-19](https://github.com/GloriousEggroll/proton-ge-custom/releases/tag/GE-Proton11-19). Follow the [Steam setup guide](linux/LINUX-STEAM.md), and leave a working Steam entry alone while trying an alternate profile. This command prints the baseline options without launching anything:

```sh
python3 -B linux/scarlight-profile.py --profile 4k --format shell
```

## Validation and current development

| Configuration | Evidence |
| --- | --- |
| **Public 4K baseline** | Play-tested on Radeon RX 9070 XT / Mesa RADV using manual Steam/Proton launch, Series X, a 1920×1088 FSR 4.1.2 context upscaled to 3840×2160, a 60 FPS cap, and frame generation off. A cap is not guaranteed play performance. |
| **Public 1440p profile** | Experimental: 0.75 render scale, 60 FPS base cap request, and FSR frame generation ×2. Settings are covered by offline tests; this public profile has not passed physical dual-display validation. |
| **Public Auto adapter** | [Opt-in](linux/LAUNCH.md). Uses a known output mode when available; the public adapter falls back to a safe profile when it cannot identify one. It does not change modes. |
| **Local 11.19.2 candidate** | Separate from the public release. A local Steam/Gamescope launch with VODKA 0.7.7 has confirmed 1440p output and FSR ×2. The 100 FPS base cap is a launch target; sustained output performance, dual-display operation, and rendering fixes are not yet qualified. |

The public release is validated on a limited Linux/Steam setup. Treat other GPUs, driver versions, compositors, Steam Deck, and Flatpak Steam as unverified unless a matching test is documented. Experimental changes are reviewed separately before they replace a working configuration.

## Debugging and contributing

Check [existing issues and pull requests](https://github.com/pablogonz12/ScarLight/issues) before opening a report. Include exact ScarLight, VODKA, Proton, GPU and driver versions, the Steam session type, display mode, and a short set of reproducible steps. For performance comparisons, use the same scene, settings and warmed caches, and keep rendered FPS separate from generated output FPS. Share only redacted log excerpts, not saves, full logs with private paths, or game/runtime files.

For a pull request, keep each change focused, say what was verified on real hardware versus with offline fixtures, and document what would justify enabling it by default. See the [CI workflow](.github/workflows/scarlight-linux-ci.yml) for the public project's offline checks.

## Upstream, credits and distribution

The project's own code is [GPL-3.0-or-later](LICENSE). See [upstream details](UPSTREAM.md) and [credits](CREDITS.md) for VODKA, VIctory, GE-Proton, vkd3d-proton, and other contributors. ScarLight does not distribute VODKA or Proton in the public package, game data or executables, SDK material, or vendor libraries. Use only inputs you have permission to use in your environment. This project is independent and is not affiliated with Xbox, Valve, or the game publishers.
