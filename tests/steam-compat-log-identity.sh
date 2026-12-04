#!/usr/bin/env bash
# Synthetic wrapper identity test: fake Wine never opens the test executable.
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d)"
trap 'rm -rf -- "$T"' EXIT
TEST_HOME="$T/profile"
CT="$TEST_HOME/.local/share/Steam/compatibilitytools.d"
TOOL="$CT/Scarlight"
mkdir -p "$TOOL/files" "$CT/GE-Proton11-14/files/bin"
cp "$ROOT/tools/steam-compat/"{scarlight,BASE} "$TOOL/"
printf 'fake wrapper executable\n' > "$TOOL/files/victory-default.exe"
printf 'fake input\n' > "$T/private-fixture.exe"
cat > "$CT/GE-Proton11-14/files/bin/wine" <<'MOCK'
#!/usr/bin/env bash
# No target execution. Record whether the wrapper requested execution.
for arg in "$@"; do
  if [ "$arg" = --execute ]; then printf 'mock execution requested\n'; exit 0; fi
done
printf 'mock bind requested\n'
MOCK
chmod +x "$CT/GE-Proton11-14/files/bin/wine"
launch() {
  local data="$1"; shift
  env -i PATH="$PATH" HOME="$TEST_HOME" STEAM_COMPAT_DATA_PATH="$T/$data" "$@" \
    bash "$TOOL/scarlight" run "$T/private-fixture.exe" >/dev/null 2>&1
}
printf 'version=11.14.99\ncommit=0123456789abcdef0123456789abcdef01234567\n' > "$TOOL/VERSION"
launch packaged-bind SCARLIGHT_DRY_RUN=1
launch packaged-runtime
printf "EXTRA_ENV='SCARLIGHT_DRY_RUN=1'\n" > "$TOOL/scarlight.conf"
launch config-bind
printf "EXTRA_ENV='SCARLIGHT_DRY_RUN='\n" > "$TOOL/scarlight.conf"
launch config-runtime SCARLIGHT_DRY_RUN=1
rm "$TOOL/scarlight.conf"
# Missing and malformed metadata must not be presented as a verified identity.
rm "$TOOL/VERSION"
launch unknown-bind SCARLIGHT_DRY_RUN=1
printf 'version=invalid value\ncommit=invalid value\n' > "$TOOL/VERSION"
launch invalid-bind SCARLIGHT_DRY_RUN=1
python3 - "$T" <<'PY'
from pathlib import Path
import re,sys
root=Path(sys.argv[1])
expected={
 "packaged-bind": ("11.14.99", "0123456789abcdef0123456789abcdef01234567", "bind", "mock bind requested"),
 "packaged-runtime": ("11.14.99", "0123456789abcdef0123456789abcdef01234567", "runtime", "mock execution requested"),
 "config-bind": ("11.14.99", "0123456789abcdef0123456789abcdef01234567", "bind", "mock bind requested"),
 "config-runtime": ("11.14.99", "0123456789abcdef0123456789abcdef01234567", "runtime", "mock execution requested"),
 "unknown-bind": ("dev", "unknown", "bind", "mock bind requested"),
 "invalid-bind": ("dev", "unknown", "bind", "mock bind requested"),
}
for case,(version,commit,mode,marker) in expected.items():
 log=(root/case/"scarlight.log").read_text()
 headers=[line for line in log.splitlines() if re.match(r'^\d\d:\d\d:\d\d ---- run ',line)]
 assert len(headers)==1, (case,len(headers))
 h=headers[0]
 assert f"version={version} " in h, (case,"version")
 assert f"package_commit={commit} " in h, (case,"package commit")
 assert f"mode={mode} " in h, (case,"mode")
 assert re.search(r'\butc=\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ\b',h), (case,"UTC date")
 assert re.search(r'\bsession_pid=\d+\b',h), (case,"session PID")
 assert "private-fixture" not in h and "game=" not in h and str(root) not in h, (case,"private path")
 assert marker in log and re.search(r'^\d\d:\d\d:\d\d exit 0$',log,re.M), (case,"mock result")
print("6 package identity/mode/privacy cases passed")
PY
