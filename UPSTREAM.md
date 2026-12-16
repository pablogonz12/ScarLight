# Upstream and attribution

ScarLight's Linux profile helper targets **[VODKA v0.7.6](https://github.com/skuza-oss/vodka/releases/tag/v0.7.6)**,
by skuza and the VODKA contributors, at upstream commit
[0f331e0875b1fec4acfb663a098a4d4bd7bc0fdc](https://github.com/skuza-oss/vodka/commit/0f331e0875b1fec4acfb663a098a4d4bd7bc0fdc).
VODKA has its own GPL-3.0-or-later [license](https://github.com/skuza-oss/vodka/blob/v0.7.6/LICENSE),
credits, and distribution. That project is an external dependency, not copied,
repackaged, changed, or endorsed by this repository.

The ScarLight scripts here are original GPL-3.0-or-later code. Existing ScarLight
and VIctory authorship is retained in history and in the historical
[credits](CREDITS.md). The [license](LICENSE) from the parent revision remains
with the repository. Do not put game data, SDK binaries, logs, saves, or private
runtime paths in the source tree.

To evaluate a new upstream version, compare its documented CLI options and
environment parsing with the pinned release. Verify distribution checksums
under the upstream process, run the offline profile tests, and then validate the
same fresh and return-switching Steam runs in a separate prefix. Do not assume a
new upstream release passes because the generator still emits JSON. This
repository does not update or download runtimes.
