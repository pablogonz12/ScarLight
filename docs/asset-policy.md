# Asset policy (rule #1)

**No unauthorized proprietary material may be committed, packaged or shared.**
This is a distribution requirement, not a certification of every historical
branch, tag or release. Local interoperability work must be authorized and
restricted to what is needed; do not bypass licensing or access controls.
Neither possession of an artifact nor a technical test establishes redistribution rights.

## Not allowed

In any form (files, string literals, fixtures, snapshots, docs):

* assets: models, textures, shaders, audio, video, text, archives;
* the executable or any part of it: data sections, strings, tables,
  resources, code beyond the signatures below;
* anything derived from those: converted assets, decompiled or
  disassembled code, shader dumps, extracted tables, screenshots.

## Allowed

* independently written implementation code and public-source code with verified
  compatible licences and preserved notices;
* interoperability facts only where the source, authorization and right to publish
  them are documented; do not publish private build identifiers, extracted
  code or access-control bypass material;
* generated synthetic test data with no third-party content.

Do not infer redistribution rights for a table, constant array, signature or
other data from the surrounding repository's licence. Record the original
source, author, exact revision, applicable licence or explicit permission,
and any limitations on each third-party component.

## Our own recordings

`docs/img/` holds terminal recordings of our tools (`launcher.gif`): a
screencast of a shell, made on our machines with `tools/scarlight-launcher/demo/record.py`,
which runs the launcher against a throwaway profile and a throwaway `HOME`, so
no personal path, user name or title name can appear in it. A GIF is binary by
construction, so files under `docs/img/` skip the file-type allowlist and the
text/`NUL`-byte check (`RECORDING_PREFIXES` in `xtask/src/policy.rs`); the size
limit and the forbidden-signature list still apply, and nothing else in the tree
gets this exemption. A recording is of our own interface, never of a title:
no frames, no shaders, no game assets.

## BCPack decoder

The historical unverified binary table is absent from this integration
checkout, and third-party SDK decoder libraries are not part of its intended
package. The source-built standalone decoder combines public codec code with
documented synthetic format reconstruction. See the
[decoder provenance and limitations](../crates/victory-formats/vendor/standalone-bcpack/README.md)
and original notices. Reconstruction from an authorized local reference is
not itself a legal clearance; its inputs, methodology and output rights
require review before redistribution. Explicit local providers remain
optional overrides, subject to the operator's authorization and licensing.

Earlier refs and uploaded archives must be examined separately. No exception
is granted for redistributing the historical table or a vendor SDK library.

The built-in path supports all seven BC block formats and rejects malformed
requests without publishing partial output. The legacy explicit providers
retain their original supported-format limits.

## Where data lives

Outside the repository, configured in `victory.toml`: `game_dir` (the
user's dump), `test_titles`, and `cache_dir` for everything derived
(default `%LOCALAPPDATA%\victory\cache`).

## Enforcement

1. `.gitignore` keeps common data types out of `git status`.
2. `cargo xtask policy` (run by the pre-commit hook; install with
   `cargo xtask install-hooks`) is an allowlist: files must have an allowed
   type, be under 640 KiB, contain no binary data or known binary
   signatures, and hold no long hex/base64 runs. Exceptions need an entry
   with a reason in `xtask/src/policy.rs`.
3. At runtime, everything that writes derived data calls
   `victory_core::ensure_outside_repo`.
4. Tests that need real files take their paths from environment variables
   and skip when unset. They assert on properties, never on snapshots.

## Distribution review and incident response

A passing source-tree check is necessary, not sufficient. Before publishing,
review the exact source revision and archive manifest, the provenance of
code and data, all included dependencies and their notices, and any
corresponding-source requirements. Treat generated tables and imported
components with unresolved rights as blockers, not as policy exceptions.

If a concern is identified, stop new distribution of the affected material,
record the affected refs, assets and rights questions without copying the
material, and obtain a rights assessment. A corrective commit does not
remove historical copies. Coordinate any authorized remediation of historical
refs and release assets with maintainers, hosting-provider requirements and
legal advice; do not unilaterally rewrite shared history or republish disputed
material elsewhere. Respond to legitimate notices through the proper process.

The checks in this repository detect certain file types and content patterns;
they cannot determine copyright ownership, licensing compliance or lawful use.
