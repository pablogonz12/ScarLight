# 11.19.3: tested source and limits

Upstream: [VODKA v0.8.1 at da4549a766325faecbd58d7c0b830b1614d2b44b](https://github.com/skuza-oss/vodka/tree/da4549a766325faecbd58d7c0b830b1614d2b44b). The integrated patch is the complete, ordered Rust diff of the played build, including the 11.19.2 binding work. Apply it **once** to a clean upstream checkout; do not apply the historical binding-only patch first.

~~~sh
# In an authorized separate VODKA checkout; SCARLIGHT_SOURCE is this source release.
(
set -eu
: "${SCARLIGHT_SOURCE:?Set this to the absolute path of this source release}"
test "$(git rev-parse HEAD)" = da4549a766325faecbd58d7c0b830b1614d2b44b
test -z "$(git status --porcelain --untracked-files=no)"
patch="$SCARLIGHT_SOURCE/patches/vodka-0.8.1-11.19.3.patch"
echo "407fc340394759b5ac4059bd04d4929791cea835c06ca55ef95c3f7b98016038  $patch" | sha256sum -c -
git apply --check "$patch" && git apply "$patch"
export VODKA_BUILD_ID=scarlight-v081-binding-pr422-426-407fc3403947
cargo build --frozen --release --target x86_64-pc-windows-msvc -p larp --bin vodka
)
~~~

Use upstream's pinned release prerequisites and matching shaders. The local build used rustc 1.98.1, x86-64-v3, fat LTO, one codegen unit, MSVC target with clang-cl/lld-link and Microsoft DXC 1.10.2611. Those are prerequisites/configuration, not things the shell snippet installs. Seven Rust graphics files changed. The 197 shader assets were byte-identical to the previous local 0.8.1 package. The played PE SHA-256 was `c476815d014ee9b5345be73b65f4209bed762604903b63e3d8e4b1fe2fb4d8a5`; the build ID and digest identify the reference, not a byte-identity guarantee across toolchains.

## Tested launch

RX 9070 XT, Mesa RADV, GE-Proton11-19, Series X profile, 3840×2160 output, FSR 4.1.2 Performance (0.5; reported context 1920×1088), 60 FPS title mode, VSync on, frame generation off. The local wrapper kept `LARP_PROMOTE_BINDINGS=0` and `LARP_SUBMIT_AHEAD=0`. It also selected `LARP_TILES_AFTER_COPIES=0` on its confirmed physical 4K output. To request those values with the portable adapter on a known RADV system, retain your verified VSync/Steam setup and prefix and use:

~~~sh
LARP_PROMOTE_BINDINGS=0 LARP_SUBMIT_AHEAD=0 python3 linux/scarlight-launch.py --profile 4k --target-mode 3840x2160 --frame-generation off --tested-4k-policy --preview
~~~

Do not spoof a physical target to enable this policy. The portable adapter can detect the focused physical mode on supported desktop sessions; it does not infer a TV from a Gamescope virtual output. Omit the tested-policy option for portable conservative defaults. See [running instead of previewing](LAUNCH.md). Machine-specific discovery of the title, Steam and desktop paths stays local.

The player preferred this configuration. In one warm active-render sample (≥2,000 draws/frame), the preview averaged 58.73 FPS over about 9:15, versus 57.18 in earlier samples of the same workload band. In the higher-load band (≥7,000 draws/frame) it was 58.50 versus 54.19. Routes and actions differed; these are observations, not a controlled performance gain or a guarantee of 60 FPS. A 1.107-second Present stall was recorded. No terminal fault marker was observed in that candidate session. This comparison measures the bundle, not any one patch. Balanced is a later test.
