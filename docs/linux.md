# Linux setup (Mesa)

ScarLight is a Linux Steam compatibility tool. See [Steam setup](steam.md),
[release installation](RELEASES.md), and [hardware coverage](hardware.md).
Use only software and local provider files you have permission to use in this
runtime. No game files or decoder-provider binaries are supplied.

## Build

Use the toolchain pinned in `rust-toolchain.toml`. Linux cross-builds require
Clang, LLD, and cargo-xwin:

```bash
cargo xwin build --release -p victory --features diagnostics --target x86_64-pc-windows-msvc --locked
```

The executable is `target/x86_64-pc-windows-msvc/release/victory.exe`.
A release package also identifies its source commit, Proton base, graphics
libraries and their corresponding source. Do not substitute another graphics
library pair while retaining the original package's verification claims.

## Steam and Proton

Install the tool beside an installed GE-Proton in Steam's `compatibilitytools.d`.
Keep previous versions installed for rollback. The exact setup and configuration
fields are documented in [steam.md](steam.md).

The fast path requires a compatible paired Proton and access to `/dev/udmabuf`.
The wrapper checks the installed runtime and selects safe settings when the
required capabilities are absent. `FAST=0` requests the safe path. Use
`scarlight --print` to inspect the selected runtime without launching anything.
See [the Proton fast path](linux-proton.md) for the actual requirements and
switches supported by this runtime line.

## Explicit decoder provider

The package contains neither a BCPack table nor a proprietary decoder DLL.
Configure one supported provider mode explicitly, using a local file you are
permitted to use and its expected identity. Provider selection is separate from
Proton selection. Without a supported provider, BCPack requests fail before
payload access; a table-free package alone is not a complete runtime setup.
The command-line options and their mutually exclusive modes are documented in
[linux-proton.md](linux-proton.md).

## Graphics libraries and diagnostics

Use the package's declared D3D12 pair and the selected Proton's DXGI. Compiler
DLLs required by a particular setup are supplied separately by the user subject
to their licenses. Keep all such files outside the source repository.

The Steam wrapper writes `scarlight.log` in its compatibility-data directory.
Report the exact source/package identity, selected Proton, Mesa version, GPU,
and sanitized failure messages. A missing graphics device or compiler in a test
runner is not a passing test and is not evidence of gameplay correctness.

Keep the cache location and graphics stack consistent when comparing runs.
Do not publish game files, screenshots, shader dumps, or game-content hashes.
See [asset policy](asset-policy.md) and [testing](testing.md).
