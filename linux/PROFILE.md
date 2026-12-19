# ScarLight graphics profile generator

This standalone Python 3.8+ helper prints settings for an **external** installation of
[VODKA v0.8.1](https://github.com/skuza-oss/vodka/releases/tag/v0.8.1), by skuza and contributors
([pinned source](https://github.com/skuza-oss/vodka/tree/0f331e0875b1fec4acfb663a098a4d4bd7bc0fdc)).
The ScarLight helper is original GPL-3.0-or-later code. It includes no upstream source,
runtimes or game files.

| Profile | Output | FSR render scale | Cap setting | FSR frame generation | Console preset |
| --- | --- | --- | --- | --- | --- |
| 4k | 3840×2160 | 0.5 | 60 | Off | Series X |
| 1440p | 2560×1440 | 0.75 | 60 | Off (2× opt-in) | Series S |
| safe | 1920×1080 | 0.75 | 60 | Off | Series S |

Both main profiles request roughly 1920×1080 internally. The renderer can align sizes
to a tile boundary (e.g. 1920×1088 at 4K). The cap setting and 2× generation are requests,
not measurements, and generation cannot substitute for stable rendered FPS.

~~~sh
python3 -B scarlight-profile.py --display 3840x2160
python3 -B scarlight-profile.py --profile 1440p --format shell
python3 -B scarlight-profile.py --profile 1440p --frame-generation off
python3 -B test_scarlight_profile.py -v
~~~

Auto requires the caller to supply the active output's **physical** width and height in
pixels. It chooses the largest supported profile fitting both dimensions; with no
mode or smaller dimensions, it selects safe. If the calling application cannot
identify a unique active output, omit the mode. The helper does not query any
compositor or detect a display's refresh rate. An explicit profile takes precedence.
The FSR frame generation override is optional; the safe profile never enables it.

The JSON output separates the environment variables from the CLI arguments, so a
caller can pass each as data. The shell format prints only the graphics exports
and a comment with the required console argument. The external VODKA core CLI and
matching FSR runtime are separate requirements; these outputs are not settings for
the Tauri launcher. The helper does not start anything, read settings, or write
to disk. Tests verify the printed values, not Steam integration, FSR availability,
performance, or compositor behavior.

See the pinned [VODKA Linux guide](https://github.com/skuza-oss/vodka/blob/v0.8.1/linux/README.md)
and [VODKA upstream documentation](https://github.com/skuza-oss/vodka/blob/v0.8.1/README.md).
