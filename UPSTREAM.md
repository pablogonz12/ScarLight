# Upstream, changes and attribution

ScarLight 11.19.3 targets [VODKA v0.8.1](https://github.com/skuza-oss/vodka/releases/tag/v0.8.1), by skuza and the VODKA contributors, at [da4549a766325faecbd58d7c0b830b1614d2b44b](https://github.com/skuza-oss/vodka/commit/da4549a766325faecbd58d7c0b830b1614d2b44b). VODKA has its own GPL-3.0-or-later [license](https://github.com/skuza-oss/vodka/blob/v0.8.1/LICENSE), credits and release process. The source patches here cover only the identified graphics changes. See [CREDITS.md](CREDITS.md) and [LICENSE](LICENSE). GE-Proton, Mesa, AMD FidelityFX and their respective authors retain their own licenses. No upstream endorsement or affiliation is implied.

Exact sources integrated:
- [11.19.2 binding optimization](https://github.com/pablogonz12/ScarLight/tree/07f4bdc17cfb0081dad26f8a43f528a23f306a9c).
- [#422](https://github.com/pablogonz12/ScarLight/pull/422) at `20d8d46ee937bf5645e4b56ec7744a3096a2d767`: warm manifest miss.
- [#423](https://github.com/pablogonz12/ScarLight/pull/423) at `72228c421853574b18698ca70bedd2a797ac81d5`: launcher selection of the existing sparse-map ordering arm, plus the narrow 4K local condition as a portable option. No additional Rust patch.
- [#424](https://github.com/pablogonz12/ScarLight/pull/424) at `3d3b6a5362d17f27f816c8cd5116eba1063ba890`: singleton worker selection.
- [#425](https://github.com/pablogonz12/ScarLight/pull/425) at `afb2794700d4af2e01314105241ada39549d4fdd`: selective buffer-view watch refresh.
- [#426](https://github.com/pablogonz12/ScarLight/pull/426) at `4f3f1daa12a3dcce950cd475fa135e79e39876a2`: avoid unnecessary completed-flight range clones.

See the [source recipe and scope](linux/VODKA-0.8.1.md). The old binding-only patch remains for reference; it is not applied on top of the combined patch. ScarLight scripts and patches are GPL-3.0-or-later. There are no game files, screenshots, runtime binaries, vendor assets, machine-local paths or raw logs in this source release.
