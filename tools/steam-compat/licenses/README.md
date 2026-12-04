# Licences of what a ScarLight release ships

The tarball that `tools/steam-compat/package.sh` builds carries third-party software, including
vkd3d-proton and Rust crates linked into the executable. Their notices travel with it, and
`files/licenses/VERSIONS.txt` in the tarball names the vkd3d-proton
exact version and where its corresponding source is. DXC's two DLLs are supported but not packed (see
below), so their notices are kept here for the `--include-dxc` build a packager may make for their own
use.

| File | What it covers | Terms |
|---|---|---|
| `crates/` | Notices for the updated Rust crates in the locked executable dependency graph; see `crates/PROVENANCE.md` for versions, checksums and selected licence alternatives | MIT, BSD-3-Clause, CC0-1.0, Zlib |
| `vkd3d-proton-LGPL-2.1.txt`, `LGPL-2.1.txt` | vkd3d-proton's `d3d12.dll` and `d3d12core.dll` (Direct3D 12 on Vulkan) | the project's own notice, then the full LGPL-2.1; LGPL-2.1-or-later |
| `DXC-LICENSE-MS.txt` | DXC's `dxil.dll` and `dxcompiler.dll` as released by Microsoft | Microsoft's licence terms for the DXC binaries, including the section that makes the distributable files redistributable with their notices |
| `DXC-LICENCE-MIT.txt` | DXC's own source | MIT |
| `DXC-LICENSE-LLVM.txt` | LLVM, which DXC is built on | University of Illinois/NCSA |
| `DXC-CLANG-LICENSE-Apache-2.0-LLVM.txt` | Clang, which compiled it | Apache-2.0 with LLVM exception |

- **vkd3d-proton** — <https://github.com/HansKristian-Work/vkd3d-proton>. The DLLs are redistributed
  unmodified, as LGPL-2.1 allows, and the release records the exact tag they came from. LGPL-2.1
  section 6 covers distributed object code: the source for that tag is the tag's source archive, named
  in `VERSIONS.txt`, attached to the same release, and backed by the written offer there (three
  years). They are shipped beside ScarLight, never linked into it.
- **DXC** — <https://github.com/microsoft/DirectXShaderCompiler>. Not shipped in a release: Microsoft's
  terms for those binaries limit them to use on Windows and condition redistribution, so the packager
  does not pass them on (`package.sh --include-dxc` is the opt-in, for someone packaging for their own
  use, and copies all five notice files above unmodified). ScarLight looks for `dxil.dll` and
  `dxcompiler.dll` in its `files/` folder and runs without them; the user puts their own copies there.

**Microsoft's `d3dcompiler_47.dll` is not shipped** and never goes into a release. It is optional — the
entry script runs on Wine's built-in compiler, and if you have a copy you are licensed to use, point
`D3DCOMPILER` in `scarlight.conf` at it (see the guide:
<https://github.com/pablogonz12/Scarlight/blob/main/docs/steam.md>).

ScarLight's own code is GPL-3.0-or-later; see `LICENSE`. The crate list records the updated
dependencies, not a complete inventory of all third-party code in the executable.
