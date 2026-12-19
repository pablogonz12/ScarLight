# ScarLight on Linux: direct Steam/Proton profiles

**Scope:** a separate adapter for an existing, authorized local runtime. This is
not an upstream distribution, a native port, or a replacement for the two manual
Steam entries. Keep the known-good entries unchanged; do not install anything
into their directories. No runtime, game content, DLLs, shaders, upstream Git
history, private paths, screenshots, logs or saves belong in this repository.
The adapter must not download or update those files.

## Which path to use

- **Already using Steam:** keep the existing manual entries for play. For a
  trial, make a distinct non-Steam entry that targets the trusted Windows
  runtime executable, with its containing directory as **Start In**. Select
  Proton in Steam. Do not select a shell script as the Windows target or launch
  a second Proton instance from inside Proton.
- **Using the upstream launcher:** keep that workflow separate. Its Linux
  launcher can use umu + Proton or Wine. Its checks and environment preview
  do not prove the Steam path renders. Do not share a prefix between Wine and
  Proton. There is no reason to rebuild the runtime merely to switch profiles.

## Stable direct Steam path

Use the 4K TV profile below. Keep the existing, working VODKA/Proton Steam
entry and its vendor-runtime paths. For a new entry use the local VODKA
Windows executable as Target, its directory as Start In, and select your
installed copy of GE-Proton11-19 in Compatibility. The direct profile is
the following launch options shape, with the title supplied by the user
and paths adapted to that installation:

~~~text
LARP_RESOLUTION=3840x2160 LARP_FRAME_RATE=60 LARP_UPSCALER=fsr LARP_UPSCALER_SCALE=0.5 LARP_FRAME_GENERATION=off VKD3D_CONFIG=pipeline_library_app_cache WINEDLLOVERRIDES=d3dcompiler_47=n %command% run 'Z:\path\to\authorized-local-title.exe' --execute --console series-x
~~~

Z: is illustrative; use the actual Windows path exposed by Proton and
retain any existing VODKA paths such as LARP_GAME_DIR, LARP_FSR_PATH,
LARP_SHADER_REPLACE, data and cache paths. Confirm F9 shows the expected
render and output sizes. This direct configuration needs neither the Auto
wrapper nor frame generation. The monitor profile and automatic selection
remain experimental for this release.

## Profile contract (v0.8.1)

Select once at startup. Both profiles request FSR upscaling and **60 rendered
frames/s**. Generated images are not extra simulation frames.

| Setting | TV | Monitor |
| --- | --- | --- |
| Output | 3840×2160 | 2560×1440 |
| LARP_RESOLUTION | 3840x2160 | 2560x1440 |
| LARP_UPSCALER | fsr | fsr |
| LARP_UPSCALER_SCALE | 0.5 | 0.75 |
| LARP_FRAME_RATE | 60 | 60 |
| LARP_FRAME_GENERATION | off | off (2x opt-in) |
| LARP_FRAME_GENERATOR | not required | fsr |
| Console preset | series-x | series-s |

Use numeric ratios, not preset names. FSR generation here is **2×**, not
4×. The monitor targets about 120 displayed frames/s at 60 rendered frames/s;
neither rate is guaranteed. Neither profile changes the physical display mode.

## Isolated trial recipe

1. Confirm a working manual launch first. The upstream experimental Linux path
   requires x86-64-v3/AVX2, a 64-bit hardware Vulkan driver and D3D12 through
   vkd3d-proton with Shader Model 6.6 and enhanced barriers. A software adapter
   is not a suitable test. Verify locally supplied shader compiler, matching
   shaders, FSR loader and upscaler; the monitor also needs the FSR generation
   library. Fail clearly if a requirement is missing, without fetching files.
2. Keep the test entry's Steam-managed prefix independent. Use empty, writable
   ScarLight-specific data and cache directories outside the checkout. Choose
   separate logs per profile; keep previous evidence before relaunching. Never
   point a test at live saves. Only expose the specific directories required by
   Steam's container, not the entire disk.
3. Put any **native Linux** selector before Steam's `%command%` placeholder.
   Preserve Steam's runner and argument boundaries, including paths with spaces.
   Set options for the child process only. Keep host paths in Linux form;
   resolve runtime paths against the prefix's actual mapping. Never evaluate
   a user-supplied shell string. Preserve existing loader overrides. The
   reference setup used `VKD3D_CONFIG=pipeline_library_app_cache` and the
   native `d3dcompiler_47` override.
4. For automatic selection, prefer an explicit override. In Gamescope use the
   active nested mode, not the host desktop. In Niri use the focused output's
   current physical mode, not scaled logical size. On ambiguous input leave
   the manual choice available. Preview decisions without launching; switch
   only at the next launch.
5. Check the actual hardware adapter, output dimensions, FSR context, generation
   status, controller input, and clean exit on each display. A printed command
   or a configured entry is **not** a successful play test. For rollback, close
   the test and use the untouched manual entry. Do not delete the original
   prefix or saves.

## Historical v0.7.6 evidence

For the 0.8.1 test and exact source patch, see [the build notes](VODKA-0.8.1.md).

An existing manual Steam setup on a Radeon RX 9070 XT (RADV GFX1201) with
GE-Proton11-19-x86_64 and runtime v0.7.6 reported an FSR context with
`max_render=1920x1088` and `max_upscale=3840x2160` for the TV profile. These are
context maxima, not per-frame resolutions. Across 143 periodic host samples
with more than 2,000 draws/frame, median was 60.0 FPS, mean 57.4, minimum
41.6. This is a sample from one session, not a locked 60 FPS guarantee or an
adapter benchmark. The monitor entry was configured, but the available 2×
generation log was 1280×720 to 1920×1080, **not** 1440p. A live 1440p test
and end-to-end automatic selection in Steam remain unverified.

References: [upstream Linux support](https://github.com/skuza-oss/vodka/blob/v0.7.6/linux/README.md),
[numeric scale parsing](https://github.com/skuza-oss/vodka/blob/v0.7.6/crates/larp-hle/src/settings.rs#L218-L226),
[frame generation options](https://github.com/skuza-oss/vodka/blob/v0.7.6/crates/larp-game/src/settings.rs#L643-L659).
