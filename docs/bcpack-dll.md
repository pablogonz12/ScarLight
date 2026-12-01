# Optional host BCPack decoder

For a trusted local decoder compatible with the independently observed Win64 C
ABI `HRESULT BCPackDecompress(size_t mode, void *dst, size_t expected,
const void *src, size_t packed)`, select it explicitly with
`--bcpack-dll <absolute-local-drive-path> --bcpack-dll-blake3 <64-hex-digest>`.
There is no default, discovery, or fallback. `--require-bcpack-provider`
requires either this pair or the existing table pair. The DLL selection is
mutually exclusive with tables and with `--require-bcpack-tables`; that old
flag continues to require tables specifically.

The digest is an identity check, **not** proof of origin, compatibility or
safety. Only select a decoder you trust and are entitled to use. The DLL is
bounded to 128 MiB, opened with read-only sharing (denying write/delete), and
hashed through that held handle; its resolved volume must be a fixed drive.
Dependency lookup is restricted to System32. This is a cooperative-host
boundary, not protection against a malicious process running as the same user.
The decoder remains loaded and the file handle held while the provider lives;
calls are serialized. Only BCPack modes 1 and 3–7 are forwarded.

Without `--execute` the file and digest are checked before title access but the
DLL is not loaded and no decode is performed. Execute loads and registers it
before title access. A verified dry run is not a decode or compatibility test.

## Private Steam compatibility tool configuration

For a build with the provider-aware Steam wrapper, put shell assignments in the installed tool's
private `scarlight.conf` alongside `scarlight` (it is sourced by the wrapper).
For example, replace both placeholders locally, keeping the quotes:

```sh
SCARLIGHT_BCPACK_DLL='/absolute/local/path with spaces/decoder.dll'
SCARLIGHT_BCPACK_DLL_BLAKE3='64-hex-digit-digest'
```

Use a private, user-readable configuration file and do not put the path or
digest in the repository. Do not set the table variables at the same time.
The existing `SCARLIGHT_BCPACK_TABLES` and `SCARLIGHT_BCPACK_BLAKE3` pair
remains the alternative. Environment variables also work when actually passed
to the wrapper, but a shell's environment is not necessarily Steam's.
Do not use `EXTRA_ENV` for the path: it is split on whitespace.

This wrapper can start without a provider. Bind-only runs and titles that use
only raw or zlib data do not require one. Without a provider, requests that
actually use BCPack are rejected with E_NOTIMPL: this is not support for those
titles. When configuring a provider, choose exactly one complete path/digest
pair, regardless of the package version. The wrapper converts the Unix absolute
path to Wine's `Z:` path without splitting spaces. The DLL basename must consist of ASCII letters, digits,
underscores or hyphens followed by `.dll`; graphics DLL names are disallowed.
Only in DLL mode it preserves compatible inherited and `EXTRA_ENV`
`WINEDLLOVERRIDES`, keeps the graphics settings, and adds a native-only entry
for that basename. Conflicting decoder overrides, wildcard entries and
unsupported override syntax fail closed rather than being silently discarded.
The app still checks the resolved file, volume and digest; this configuration
does not itself establish that a Wine drive or DLL is usable.
