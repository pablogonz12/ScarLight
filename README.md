> **Development integration branch, not a numbered release.** Compatibility,
> exact-package verification and redistribution review are still in progress.
> Passing tests is not a legal clearance or a release approval.

<div align="center">

<img src="docs/brand/logo.svg" alt="ScarLight" width="420">

<br>

[![CI](https://img.shields.io/github/actions/workflow/status/pablogonz12/Scarlight/ci.yml?branch=main&style=flat-square&labelColor=14072c&label=CI&color=ff2e63)](https://github.com/pablogonz12/Scarlight/actions/workflows/ci.yml)
[![Linux: builds on it](https://img.shields.io/github/actions/workflow/status/pablogonz12/Scarlight/linux.yml?branch=main&style=flat-square&labelColor=14072c&label=linux%20build&color=19d8ff)](https://github.com/pablogonz12/Scarlight/actions/workflows/linux.yml)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-ff7a3d?style=flat-square&labelColor=14072c)](LICENSE)
[![Stars](https://img.shields.io/github/stars/pablogonz12/Scarlight?style=flat-square&labelColor=14072c&color=ffb347)](https://github.com/pablogonz12/Scarlight/stargazers)

# ScarLight

**Experimental Xbox Series compatibility layer for Linux and Mesa.**

ScarLight is a Steam compatibility tool built on Proton and vkd3d-proton. It implements parts of
the Xbox Series runtime on Linux. Compatibility is limited; this is not a claim of support for the
Xbox Series catalogue.

<sub>[What it is](#what-it-is) · [What you need](#what-you-need) · [Install](#install) ·
[Status](#status) · [How it works](#how-it-works) · [Roadmap](#roadmap) · [Help wanted](#help-wanted) ·
[Credits](#credits) · [Licence](#licence)</sub>

</div>

> **25 November 2026 — ScarLight is now a Steam compatibility tool.** Until today it was a program you
> started by hand; from today it is one install, one entry in Steam's Compatibility list, and Play.
> The code is the same code; the development setup of the previous line is preserved on branch
> `legacy/amd-hub`. Why, and what moved where: [ANNOUNCEMENT.md](ANNOUNCEMENT.md).

## What it is

Games made for an Xbox Series console do not run on a PC by themselves: they expect the console's
system software, its graphics commands and its shaders. ScarLight supplies the missing console side,
so the game starts and draws on your machine instead. The Windows side it needs — files, memory,
threads, the window — comes from Proton, the same Proton Steam already uses for Windows games; your
graphics driver does the drawing.

You do not run anything from a terminal: Steam launches the game, the way it does with Proton.

## Lawful interoperability, content and testing

ScarLight is an independent, experimental interoperability project for Linux. Its intended
scope is interoperability code, not distribution of commercial software, console SDKs,
firmware, or game content. Its open-source
licence grants rights in the code covered by that licence, not in third-party products.

Use ScarLight only with software you are legally entitled and authorized to run in this
environment. Possession of a copy does not establish that authorization. Do not use the project
to defeat licensing or access controls, or to obtain or distribute unauthorized software.

- Contributions and release packages must contain only material with documented redistribution
  rights. A public repository, a file-format description, or a passing test does not by itself
  establish those rights. Preserve original authorship, notices, and corresponding-source
  obligations for all third-party components.
- Do not upload, request, share, or link to leaked or unauthorized executables, SDK files, keys,
  proprietary tables, shaders, game assets, or derived dumps. Use generated fixtures and
  sanitized diagnostics in public reports.
- Historical branches, tags and release assets require their own provenance review. A file being
  absent from a newer checkout does not establish the rights to older distributions.
- Report a suspected licensing or content issue through the repository's issue tracker using
  only the affected file or release reference and a description of the concern. Do not attach
  the suspected material. Rights holders may also use
  [GitHub's copyright process](https://docs.github.com/en/site-policy/content-removal-policies/dmca-takedown-policy).

No game files or proprietary SDK are required for the source-based test suite. See
[Contributing](CONTRIBUTING.md#testing-without-game-files) and the
[asset and distribution policy](docs/asset-policy.md).

## What you need

- **Linux with Steam**, native or Flatpak.
- **A graphics card with a Mesa Vulkan driver**: AMD (RADV) is the one tested; Intel (ANV) is checked
  offline; NVIDIA's open NVK is planned and untried.
  Vulkan 1.3 or newer. A proprietary driver is not a target of this project.
- **A Proton you already have**: GE-Proton or Valve's Proton. ScarLight uses its Wine; we neither
  ship nor fork Proton.

## Install

Install the newest release (including pre-releases):

```bash
curl -fsSL https://raw.githubusercontent.com/pablogonz12/Scarlight/main/install.sh | bash
```

For version selection and the package's dependencies, see [docs/steam.md](docs/steam.md).
Check the source, notices and release information for the exact version before installing.

The installer checks the download and reports how to install the required GE-Proton base.
To install that base too, pass `--with-proton` to bash after `-s --`.
Restart Steam, then choose **Scarlight <version>** under the game's Properties > Compatibility.
For more options and troubleshooting, see [docs/steam.md](docs/steam.md).

Two things a release leaves to you, both one step: if Steam cannot find the Proton ScarLight should run
on, name yours in `compatibilitytools.d/Scarlight-<version>/scarlight.conf` (`PROTON=`); and put your own copy of
DXC's `dxil.dll` and `dxcompiler.dll` in `Scarlight-<version>/files/` (Microsoft's binaries are not redistributed
by a Linux release). [docs/steam.md](docs/steam.md) has both.

The paired Proton the fast path needs, and the checks the Steam tool makes before it uses it, are in
**[docs/linux-proton.md](docs/linux-proton.md)**.

## Releases

Releases are on the [Releases page](https://github.com/pablogonz12/Scarlight/releases): a versioned
tarball named after the Proton it runs on — **ScarLight 11.14.1** runs on GE-Proton11-14.
[docs/RELEASES.md](docs/RELEASES.md) says what a version number means, how to install one, and how
often a new one comes.

## Status

**Experimental.** Compatibility, rendering accuracy, frame pacing and stability remain
incomplete. Previous tests used an AMD Radeon RX 9070 XT with Mesa RADV.
There is no verified current sustained gameplay FPS or catalogue-wide compatibility claim.

| Area | Status |
|---|---|
| Startup and input | Menus, audio, and controller input worked in testing. |
| Picture | The world renders, but visual artifacts remain. |
| Performance | No verified current gameplay FPS figure. Cutscene peaks do not establish sustained gameplay performance. |

The [progress report](docs/PROGRESS.md) preserves the 25 Nov 2026 diagnostics snapshot, including
its fixed-scene FPS and offline shader results. Those figures describe that build, not
current gameplay performance.

<!-- progress:start -->
[![Shader instruction coverage](https://pablogonz12.github.io/Scarlight/progress/shaders.svg)](https://pablogonz12.github.io/Scarlight/progress/)

Counted from the source on every change: which GPU instructions ScarLight can read and translate.
Live page with history: [pablogonz12.github.io/Scarlight/progress](https://pablogonz12.github.io/Scarlight/progress/).
Progress in detail — what is measured, how, and where each number comes from: [docs/PROGRESS.md](docs/PROGRESS.md).
<!-- progress:end -->

## How ScarLight differs from other Xbox Series projects

Several projects take on Xbox Series games on a PC. They aim at different platforms, so the rows below
are about fit, not quality.

| | ScarLight | Other Xbox Series projects (Windows-first layers) |
|---|---|---|
| Target platform | Linux, through Steam | Windows 10/11 x64; no Linux target documented |
| How a game is started | Picked in Steam's Compatibility list, then Play; Steam launches it | The project's own program on Windows; on Linux you would set up a Wine prefix by hand |
| What you install | A release tarball into `compatibilitytools.d`, or one `install.sh`, plus a Proton you already have | Build from source with the project's toolchain on Windows, then supply the D3D12 and DXC files yourself |
| Graphics driver focus | Built and tuned for Mesa's open Vulkan drivers: RADV first, ANV next, NVK planned | Any Direct3D 12 driver with shader model 6.6 (mesh shaders for the world) |
| Shader route | The console's RDNA2 shaders are recompiled to DXIL today, then drawn through vkd3d-proton and Vulkan; direct SPIR-V is in progress | The console's RDNA2 shaders are recompiled to DXIL and drawn through Direct3D 12 |
| Linux test coverage | One game on one card: RX 9070 XT, Mesa 26.3.1 RADV | None documented; their READMEs require Windows |

<sub>Facts as the public READMEs of those projects stated them on 25 Nov 2026; check them yourself for
anything that has changed since.</sub>

## How it works

```mermaid
flowchart TB
    S["Steam: you press Play"] --> T["ScarLight compatibility tool<br/>picks your Proton, sets up the prefix"]
    T --> P
    subgraph P["Proton (Wine): the operating-system side"]
        direction TB
        G["The game's own x86-64 code"] <-->|"console API calls"| R["ScarLight runtime<br/>console APIs · GPU command decoder · RDNA2 shader recompiler"]
    end
    R -->|"Direct3D 12 + DXIL"| V["vkd3d-proton"]
    V -->|"Vulkan + SPIR-V"| M["Mesa: RADV (tested) · ANV · NVK (planned)"]
    M --> K["Linux kernel GPU driver<br/>amdgpu · xe / i915 · nouveau"]
```

[![Mesa: built for it](https://img.shields.io/badge/Mesa-built%20for%20it-ff2e63?style=flat-square&labelColor=14072c)](https://docs.mesa3d.org/)
[![Drivers: RADV · ANV](https://img.shields.io/badge/drivers-RADV%20%C2%B7%20ANV-ff7a3d?style=flat-square&labelColor=14072c)](docs/hardware.md)
[![Vulkan 1.3](https://img.shields.io/badge/Vulkan-1.3%2B-19d8ff?style=flat-square&labelColor=14072c)](https://www.vulkan.org/)

- **Steam starts it.** The game's `.exe` is a Non-Steam Game whose compatibility tool is ScarLight.
  The tool finds your Proton, prepares the game's prefix and shader cache, and asks Steam for the same
  runtime container Proton gets.
- **Proton does the operating-system side.** The game's file, thread, memory and window calls are
  Wine's job, through the Proton you installed.
- **ScarLight does the console side.** It runs inside that Wine process next to the game: it answers
  the console system APIs the game calls, decodes its GPU command streams, and recompiles its RDNA2
  shaders and pipelines for your card.
- **vkd3d-proton and Mesa draw it.** ScarLight hands Direct3D 12 and DXIL to vkd3d-proton, which turns
  them into Vulkan and SPIR-V for Mesa's RADV (AMD) or ANV (Intel); NVK (NVIDIA) is planned. Mesa is open source,
  so the driver is ours to read, tune and fix — that is why the project is built around it. RADV on
  RDNA4 is the only one tested in a game so far; ANV's pipelines are checked offline.

Design notes: [docs/architecture.md](docs/architecture.md).

## Roadmap

To follow development as it happens, see the dated
[development log](docs/ROADMAP.md#development-log).

| Priority | Goal | Verification |
|---|---|---|
| Now | Correct high-detail geometry and resource residency | Generated draw, descriptor and memory-lifetime regressions |
| Now | Correct texture readback and temporal rendering | Generated subresource, layout and synchronization regressions |
| Now | Reduce asset streaming stalls and improve frame pacing | Stage timing, allocation contention and matched performance tests |
| Next | Improve pipeline availability and translation correctness | Synthetic shader and pipeline tests |
| Later | Explore a direct Vulkan backend | Independent conformance and performance evidence |

These are development goals, not claims of completed fixes. Historical offline results
are documented separately.

## Help wanted

The missing pieces are specific, and **people who know Wine, Proton or Mesa are the most useful of
all** — this project spends its time where those three meet:

- **Wine / Proton:** the OS-side behaviour a console game expects (threads, timing, file layout), and
  how a compatibility tool should hand work to a Proton build.
- **Mesa (RADV, ANV):** why a pipeline that builds fine still stalls on first use, shader cache
  behaviour, and what our command stream costs on the driver side.
- **vkd3d-proton:** the Direct3D 12 features a console-shaped workload leans on.
- **Rust, and the formats:** command-stream decoding, the shader translator, the RDNA2 instruction set.
- **Anyone with another Mesa card** (RDNA1-3, Vega, Arc, Xe, NVK): a run on your machine is as useful
  as a patch.

Send a [test report](https://github.com/pablogonz12/Scarlight/issues/new?template=test-report.yml) or
[bug report](https://github.com/pablogonz12/Scarlight/issues/new?template=bug-report.yml) with your
card, driver and Mesa version, kernel, distribution, Proton build, exact ScarLight source or
package identity, and a minimal sanitized diagnostic excerpt. Remove private paths, proprietary
identifiers, dumps and other third-party content; do not attach raw logs or screenshots.
Synthetic reproductions are preferred. Pull requests are welcome;
[CONTRIBUTING.md](CONTRIBUTING.md) has the build, test and asset rules, and
[Discussions](https://github.com/pablogonz12/Scarlight/discussions) is where questions go.

## Credits

ScarLight is a port of the project named in [CREDITS.md](CREDITS.md) (GPL-3.0), whose history and
authorship this tree keeps; every contributor is named there, along with the third-party licences a
release ships.

## Licence

GPL-3.0-or-later; see [LICENSE](LICENSE).

Not affiliated with or endorsed by Microsoft. Xbox and Xbox Series are trademarks of Microsoft.

The licence and third-party notices apply to their respective components. See
[CREDITS.md](CREDITS.md) and [the asset policy](docs/asset-policy.md) for attribution and
distribution requirements. Older history and packages remain subject to separate review.
