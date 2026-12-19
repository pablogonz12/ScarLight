# ScarLight 11.19.2

ScarLight provides Linux/Steam profiles and a source patch against
[VODKA 0.8.1](https://github.com/skuza-oss/vodka/releases/tag/v0.8.1).
This release does not redistribute runtime binaries, vendor SDKs, shaders,
game data, logs, configuration files from the test machine, or saves.
The original implementation remains on [legacy](https://github.com/pablogonz12/ScarLight/tree/legacy).

The patch preserves ScarLight's draw-time binding optimization with the new
VODKA core. See [the build and test notes](linux/VODKA-0.8.1.md) for the precise
upstream pin, patch, tested profile, and verification limits.

The portable profiles default to frame generation off. The experimental
1440p 2× mode is opt-in. The public launcher does not reproduce the private
SteamOS automatic display-mode setup. Keep your existing Steam entry and saves.

[Steam setup](linux/LINUX-STEAM.md) · [Profile settings](linux/PROFILE.md) · [Upstream and license](UPSTREAM.md)
