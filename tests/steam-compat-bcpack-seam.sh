#!/usr/bin/env bash
# Generated fixtures and a mock Wine only; never opens the configured table.
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d "${TMPDIR:-/tmp}/bcpack-seam.XXXXXXXX")"
trap 'rm -rf -- "$T"' EXIT
CT="$T/home/.local/share/Steam/compatibilitytools.d"
TOOL="$CT/Scarlight"
mkdir -p "$TOOL/files" "$CT/GE-Proton11-14/files/bin" "$T/data"
cp "$ROOT/tools/steam-compat/scarlight" "$ROOT/tools/steam-compat/BASE" "$TOOL/"
printf fixture > "$TOOL/files/victory-default.exe"
printf fixture > "$T/generated executable"
cat > "$CT/GE-Proton11-14/files/bin/wine" <<'PY'
#!/usr/bin/env python3
import json, os, sys
with open(os.environ["MOCK_OUTPUT"], "w") as f:
    json.dump({"argv": sys.argv[1:], "env": {
        k: os.environ.get(k) for k in (
            "VICTORY_NO_WATCHDOG", "VICTORY_RT_FALLBACK_NO_BVH",
            "VICTORY_AMBIENT", "VICTORY_TEXTURE_NO_WAIT", "VICTORY_PORT_CBV",
            "VICTORY_CARD_BUFFERS_MIN_MB", "VKD3D_CONFIG", "WINEDLLOVERRIDES")
    }}, f)
PY
chmod +x "$CT/GE-Proton11-14/files/bin/wine"
TABLE="$T/never opened/table with spaces.bin"
WTABLE="Z:${TABLE//\//\\}"
HASH="$(printf 'a%.0s' {1..64})"
COMMON=(env -i PATH="$PATH" HOME="$T/home" STEAM_COMPAT_DATA_PATH="$T/data"
  MOCK_OUTPUT="$T/call.json" SCARLIGHT_SAMPLER=0)
version() { printf 'version=%s\n' "$1" > "$TOOL/VERSION"; }
invoke() {
  local rc=0
  "${COMMON[@]}" "$@" >"$T/stdout" 2>"$T/stderr" || rc=$?
  if grep -Fq "$TABLE" "$T/stdout" "$T/stderr" ||
     grep -Fq "$WTABLE" "$T/stdout" "$T/stderr" ||
     grep -Fq "$HASH" "$T/stdout" "$T/stderr"; then
    echo 'configuration leaked to output' >&2; exit 1
  fi
  return "$rc"
}
refuse() {
  rm -f "$T/call.json"
  if invoke "$@" bash "$TOOL/scarlight" run "$T/generated executable"; then
    echo 'expected refusal' >&2; exit 1
  fi
  [ ! -e "$T/call.json" ]
  grep -q 'requires an absolute local BCPack path' "$T/stderr"
}
bash -n "$TOOL/scarlight"
version 11.14.18
refuse
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE"
refuse "SCARLIGHT_BCPACK_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=relative" "SCARLIGHT_BCPACK_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=bad"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=${HASH/a/g}"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE\\bad" "SCARLIGHT_BCPACK_BLAKE3=$HASH"
for mode in dry normal; do
  dry=()
  [ "$mode" = dry ] && dry=(SCARLIGHT_DRY_RUN=1)
  invoke "${dry[@]}" "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=$HASH" \
    bash "$TOOL/scarlight" run "$T/generated executable" --execute 'title arg'
  python3 - "$T/call.json" "$T/generated executable" "$TABLE" "$HASH" "$mode" <<'PY'
import json, sys
call = json.load(open(sys.argv[1]))
game = 'Z:' + sys.argv[2].replace('/', '\\')
table = 'Z:' + sys.argv[3].replace('/', '\\')
expected = ['run', game]
if sys.argv[5] == 'normal':
    expected += ['--execute']
expected += ['--require-bcpack-tables', '--bcpack-tables', table,
             '--bcpack-tables-blake3', sys.argv[4], '--', '--execute', 'title arg']
assert call['argv'][1:] == expected, call['argv']
assert call['argv'][0].endswith('/victory.exe')
assert call['env'] == {
    'VICTORY_NO_WATCHDOG': '1', 'VICTORY_RT_FALLBACK_NO_BVH': '1',
    'VICTORY_AMBIENT': '0.35', 'VICTORY_TEXTURE_NO_WAIT': '1',
    'VICTORY_PORT_CBV': '1', 'VICTORY_CARD_BUFFERS_MIN_MB': '1',
    'VKD3D_CONFIG': 'ignore_shared_fence',
    'WINEDLLOVERRIDES': 'd3d12,d3d12core,dxgi,d3d11,d3d10core=n,b'}
PY
done
for v in 11.14.17 untagged; do
  if [ "$v" = untagged ]; then rm -f "$TOOL/VERSION"; else version "$v"; fi
  invoke bash "$TOOL/scarlight" run "$T/generated executable" --execute
  python3 - "$T/call.json" <<'PY'
import json,sys
a=json.load(open(sys.argv[1]))['argv']
assert a[1]=='run' and a[3:]==['--execute', '--', '--execute'], a
PY
done
version 11.14.18
invoke bash "$TOOL/scarlight" --print
grep -q '^proton=' "$T/stdout"
invoke bash "$TOOL/scarlight" getcompatpath 'generated path'
python3 - "$T/call.json" <<'PY'
import json,sys
assert json.load(open(sys.argv[1]))['argv'] == ['winepath', '-w', 'generated path']
PY
if invoke bash "$TOOL/scarlight" --help; then
  echo 'unexpected help behavior change' >&2; exit 1
fi
grep -q 'unknown verb' "$T/stderr"
python3 - "$T/data/scarlight.log" "$TABLE" "$HASH" <<'PY'
import sys
log=open(sys.argv[1]).read()
assert sys.argv[2] not in log and sys.argv[2].replace('/', '\\') not in log
assert sys.argv[3] not in log
PY
echo 'generated wrapper seam checks passed'
