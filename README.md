<div align="center">

<img src="docs/brand/logo.svg" alt="ScarLight logo" width="420">

[![CI](https://img.shields.io/github/actions/workflow/status/pablogonz12/Scarlight/ci.yml?branch=main&style=flat-square&labelColor=14072c&label=CI&color=ff2e63)](https://github.com/pablogonz12/ScarLight/actions/workflows/ci.yml)
[![Linux build](https://img.shields.io/github/actions/workflow/status/pablogonz12/Scarlight/linux.yml?branch=main&style=flat-square&labelColor=14072c&label=linux%20build&color=19d8ff)](https://github.com/pablogonz12/ScarLight/actions/workflows/linux.yml)
[![License: GPL-3.0-or-later](https://img.shields.io/badge/license-GPL--3.0--or--later-ff7a3d?style=flat-square&labelColor=14072c)](LICENSE)
[![Stars](https://img.shields.io/github/stars/pablogonz12/Scarlight?style=flat-square&labelColor=14072c&color=ffb347)](https://github.com/pablogonz12/ScarLight/stargazers)

</div>

# ScarLight

**Experimental Xbox Series compatibility layer for Linux, built for Steam and Mesa Vulkan.**

ScarLight is an independent open-source project that implements parts of the Xbox Series runtime.
It runs as a custom Steam compatibility tool, uses an installed Proton for system calls, and
renders through vkd3d-proton and Mesa. Current development and testing focus on native Steam
on Linux and AMD's RADV Vulkan driver.

[Releases](https://github.com/pablogonz12/ScarLight/releases) · [Install](#quick-start) ·
[Compatibility status](#compatibility-status) · [Contribute](#contribute)

> **Early development.** One title has reached its world on a Radeon RX 9070 XT. Visual artifacts
> remain, and ScarLight does not claim support for the Xbox Series catalog.

## Quick start

1. Get the versioned ScarLight archive and its checksum from [GitHub Releases](https://github.com/pablogonz12/ScarLight/releases). The release notes identify the required GE-Proton version and any separately supplied dependencies.
2. [Verify the archive](docs/RELEASES.md#2-install-a-release), then follow the [Steam setup guide](docs/steam.md#1-install) for your native Steam `compatibilitytools.d` directory. Use only inputs and dependencies you have permission to use in this environment.
3. Restart Steam. For the title you are testing, open **Properties → Compatibility**, enable **Force the use of a specific Steam Play compatibility tool**, and select **Scarlight &lt;version&gt;**. The project is spelled ScarLight; Steam's menu uses Scarlight.

Prefer a script? The [installer source](install.sh) is available to review before you run it.
Without a pinned version, it can select a pre-release.

```bash
curl -fsSLo scarlight-install.sh https://raw.githubusercontent.com/pablogonz12/ScarLight/main/install.sh
# Review the downloaded script first.
bash scarlight-install.sh
```

See the [release guide](docs/RELEASES.md#2-install-a-release) for checksums and the
[Steam log and bind-only check](docs/steam.md#4-logs) if the tool doesn't start. ScarLight
uses the Wine in your installed Proton; it does not bundle Proton.

## Compatibility status

| Area | Verified so far |
|---|---|
| Hardware | Published game testing is on AMD Radeon RX 9070 XT with Mesa RADV. |
| Startup and input | Menus, audio, and controller input worked in testing. |
| Rendering | One title reaches its world, with visual artifacts still present. |
| Performance | There is no verified current gameplay FPS figure. Offline shader counts and cutscene peaks do not measure sustained gameplay. |

The current focus is **native Steam on Linux with Mesa RADV**. Native Windows, non-RADV
drivers, Steam Deck, and Flatpak Steam are outside this validation scope. Check the
[hardware notes](docs/hardware.md) and [dated progress report](docs/PROGRESS.md)
for test conditions and known limits.

<!-- progress:start -->
[![Shader instruction coverage](https://pablogonz12.github.io/Scarlight/progress/shaders.svg)](https://pablogonz12.github.io/Scarlight/progress/)

Counted from the source on every change: which GPU instructions ScarLight can read and translate.
Live page with history: [pablogonz12.github.io/Scarlight/progress](https://pablogonz12.github.io/Scarlight/progress/).
Progress in detail — what is measured, how, and where each number comes from: [docs/PROGRESS.md](docs/PROGRESS.md).
<!-- progress:end -->

## How it works

```mermaid
flowchart LR
    S["Steam"] --> P["ScarLight + installed Proton"]
    P --> D["Direct3D 12 / DXIL"]
    D --> V["vkd3d-proton"]
    V --> R["Vulkan / Mesa RADV"]
```

Proton supplies the Wine system environment. ScarLight implements console-facing interfaces,
interprets GPU commands, and translates RDNA2 shaders to DXIL. vkd3d-proton translates
Direct3D 12 to Vulkan for Mesa. The [architecture notes](docs/architecture.md) describe
the runtime, and the [roadmap](docs/ROADMAP.md) tracks ongoing work on rendering, shader
correctness, and loading.

## Project scope and content

ScarLight is a compatibility tool. It does not provide a game or access to one. Use only
software and files you have permission to use in this environment; owning a copy does not
by itself establish that permission. Building the project and running its source-based
tests do not require game files.

Do not upload, request, share, or link to leaked or otherwise unauthorized code, executables,
SDK material, game data, or screenshots in public project spaces. See the [asset policy](docs/asset-policy.md)
and [testing without game files](CONTRIBUTING.md#testing-without-game-files).

ScarLight is not affiliated with or endorsed by Microsoft, Valve, Rockstar Games, or
Take-Two Interactive. Xbox, Steam, and other third-party names identify the relevant platforms
or products; their owners retain their rights.

## Contribute

- **Report a bug.** Use the [bug report form](https://github.com/pablogonz12/ScarLight/issues/new?template=bug-report.yml).
  Include the build or release, Linux distribution, GPU, Mesa and Proton versions, and a sanitized
  excerpt from `scarlight.log`. Do not attach title files, assets, dumps, or private paths.
- **Help with code or testing.** Start with [Contributing](CONTRIBUTING.md) and the [open issues](https://github.com/pablogonz12/ScarLight/issues).
  The project especially welcomes work on Wine/Proton behavior, Mesa RADV, vkd3d-proton, and Rust shader translation.
- **Follow development.** If the project is useful to you, star it on GitHub so you can find it again.

## Credits and license

ScarLight is based on [VIctory](https://github.com/Marvisak/VIctory). See [Credits](CREDITS.md)
for upstream authors, contributors, and third-party notices. ScarLight's code is licensed
under GPL-3.0-or-later; see [LICENSE](LICENSE). See the [Steam compatibility-tool announcement](ANNOUNCEMENT.md)
for project history.
