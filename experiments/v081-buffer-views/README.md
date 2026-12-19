# Stable-watch buffer views: opt-in 0.8.1 CPU experiment

Keep the published binding optimization; this is a separate **source-only** draft,
not a new release. Nothing here changes the Steam launcher, driver settings or
package allowlist. It does not redistribute the upstream tree or any binaries.

**What changes:** when updating a tracked descriptor slot that still watches the
same address range, change only its reverse entry index if the same backing
allocation and endpoints remain. If only the backing changed, maintain its span
contribution but leave the watch index alone. Identical slots return immediately.
Changing the watch, or changing both the backing and entry, takes the original
invalidation path. Held descriptors and the order of the span bookkeeping are
unchanged. No shader, pipeline, texture quality or VRAM budget change is involved.

**Provenance:** This GPL-3.0-or-later source adaptation builds on the original
VODKA contributors and [justlacia's upstream PR #4380](https://github.com/skuza-oss/vodka/pull/4380)
([ba330f7](https://github.com/skuza-oss/vodka/commit/ba330f774b910f1c5dad67394a1529b6faf0b7ed)).
It is intentionally narrower than that PR. In our initial CPU replay the broader
change cut entry/backing-only work, but full churn took 0.784 vs 0.721 ms per
4,096 updates. Avoiding that regression motivated preserving the old full
invalidation path. Upstream is neither merged nor endorsed here.

## Reproduce without a GPU or a full build

With an existing checkout of public VODKA containing revision
`da4549a766325faecbd58d7c0b830b1614d2b44b`, a Rust compiler supporting
edition 2024, Python 3 and Git:

```sh
python3 experiments/v081-buffer-views/check.py /path/to/vodka --bench
```

The runner reads files at the exact revision with `git show`, independently
applies the 11.19.2 binding patch in a temporary directory, verifies the
baseline draw source, then applies this patch. It extracts the production
Picks/WatchSlots code, maps/hasher, held logic and domain tests into host-only
fixtures (opaque platform objects are placeholders). It never modifies the
supplied checkout. Omit `--bench` to run only correctness checks.

Linux x86_64, rustc 1.100.1, optimized: 11/11 baseline and 13/13 candidate
tests passed. The added cases cover entry removal/replacement without rebuilding
a snapshot, and updating the backing or losing its copy with 70 slots sharing a
watch. Both arms also exercise equal-valued allocations that must not alias, old
snapshot readers, range endpoints and large-watch teardown.

| 4,096 synthetic updates | Baseline ms | Candidate ms | Faster pairs / 9 |
| --- | ---: | ---: | ---: |
| Unchanged | 0.036 | 0.037 | 1 |
| Entry only | 0.738 | 0.252 | 9 |
| Backing only | 0.690 | 0.307 | 9 |
| Backing only, shared watch | 0.502 | 0.153 | 9 |
| All fields changed | 0.730 | 0.732 | 3 |

Medians of nine pairs with alternating execution order after discarding the
first pair, ten sweeps per case. Desktop load was not controlled; tiny
differences in the unchanged and full-churn cases are **not wins**. These
are milliseconds per batch, not per game frame.

**Promotion gate:** measure the actual distribution of these updates and time
in the heap pass, then build/test the whole runtime. Compare the same warm
route and graphical settings, separately testing visual stability, hitches and
crashes. Keep this as an experiment if the relevant update pattern is rare or if
the matched scene regresses. No end-to-end title, GPU or FPS result is claimed.
