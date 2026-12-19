# VODKA 0.8.1 source handoff

The DX12 binding optimization from the ScarLight local Windows core is preserved
by computing the prerequisites once from a finished pipeline, not on every draw.
The patch is the exact tracked Rust diff used to build the tested core. It does
not change translated shader source, game data, or shader cache policy.

1. In a separate authorized VODKA source checkout, select exact upstream
   commit `da4549a766325faecbd58d7c0b830b1614d2b44b` (tag `v0.8.1`).
2. Check and apply `patches/vodka-0.8.1-binding-needs.patch` with `git apply`
   in that checkout. Confirm only `draw.rs`, `pipeline/host.rs`, and
   `pipeline/make/prebind.rs` under `crates/larp-gpu/src` change.
3. Build the Windows x64 runtime and its matching replacement shaders using
   the pinned [upstream release build instructions](https://github.com/skuza-oss/vodka/tree/da4549a766325faecbd58d7c0b830b1614d2b44b)
   and the local toolchain. The test build used Rust 1.98.1, the Windows MSVC
   target through clang-cl/lld-link, x86-64-v3, fat LTO, one codegen unit,
   and Microsoft DXC 1.10.2611. No cross-machine binary identity is promised.
4. Test separately before swapping the core and its matching shader pack.
   Keep the prior runtime as rollback and leave the Steam prefix and saves
   unchanged. Expect changed shaders to warm on first use; do not score
   that launch against a warmed session.

## What was played

The local Steam launch loaded build
`scarlight-da4549a76632-bindingneeds-fcfd9461cdd4`. Its 4K test used GE-Proton11-19,
Series X, FSR 4.1.2 with a 1920×1088 context rendering to 3840×2160, VSync on,
the title's 60 FPS mode, and frame generation off. The test profile used
`LARP_UPSCALER_SCALE=0.5`, `LARP_PROMOTE_BINDINGS=0`, and `LARP_SUBMIT_AHEAD=0`.
These last two are the trial settings, not general public defaults.
The player reported that it felt better; no matched warmed performance comparison,
locked 60 FPS, or long-run stability claim is made.

The private SteamOS wrapper requested FSR 2× only for its identified 1440p/205 Hz
mode; 1440p/60 Hz and 4K ran with FG off. That machine-specific wrapper, its detection
and local paths are not shipped. The portable profiles default to FG off and let
you opt in to 2× for a known display. No change to a user's Steam entry is automatic.

An isolated GE-Proton smoke test identified 0.8.1 and validated 25,904 embedded
shader programs. A host-only binding prereq fixture passed 16,513 stage combinations.
The candidate PE SHA-256 was
`e5ce01eeef9ccb1259855759278925bbaacd7413446fb58619cba518c1fc33ae`
for reference, not as a download or a requirement for independently built binaries.
