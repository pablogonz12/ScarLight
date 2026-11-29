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
