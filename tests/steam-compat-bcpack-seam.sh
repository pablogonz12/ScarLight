#!/usr/bin/env bash
# Generated fixtures and a mock Wine only; never opens the configured provider.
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
    }, "runtime": {k: os.environ.get(k) for k in (
        "WINESERVER", "WINEDLLPATH", "LD_LIBRARY_PATH", "WINEPREFIX")}}, f)
PY
chmod +x "$CT/GE-Proton11-14/files/bin/wine"
cat > "$CT/GE-Proton11-14/files/bin/wineserver" <<'SH'
#!/usr/bin/env bash
printf '%s\n' "$@" > "$MOCK_OUTPUT"
SH
chmod +x "$CT/GE-Proton11-14/files/bin/wineserver"
TABLE="$T/never opened/table with spaces.bin"
WTABLE="Z:${TABLE//\//\\}"
DLL="$T/never opened/decoder.dll"
WDLL="Z:${DLL//\//\\}"
HASH="$(printf 'a%.0s' {1..64})"
COMMON=(env -i PATH="$PATH" HOME="$T/home" STEAM_COMPAT_DATA_PATH="$T/data"
  MOCK_OUTPUT="$T/call.json" SCARLIGHT_SAMPLER=0)
version() { printf 'version=%s\n' "$1" > "$TOOL/VERSION"; }
invoke() {
  local rc=0
  "${COMMON[@]}" "$@" >"$T/stdout" 2>"$T/stderr" || rc=$?
  if grep -Fq "$TABLE" "$T/stdout" "$T/stderr" ||
     grep -Fq "$WTABLE" "$T/stdout" "$T/stderr" ||
     grep -Fq "$DLL" "$T/stdout" "$T/stderr" ||
     grep -Fq "$WDLL" "$T/stdout" "$T/stderr" ||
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
  grep -q 'scarlight: .*BCPack' "$T/stderr"
}
no_provider() {
  for mode in dry normal; do
    dry=()
    [ "$mode" = dry ] && dry=(SCARLIGHT_DRY_RUN=1)
    rm -f "$T/call.json"
    invoke "${dry[@]}" bash "$TOOL/scarlight" run "$T/generated executable"
    python3 - "$T/call.json" "$T/generated executable" "$mode" <<'PYTEST'
import json,sys
c=json.load(open(sys.argv[1]))
assert c['argv'][1:]==['run','Z:' + sys.argv[2].replace('/',chr(92))]+(['--execute'] if sys.argv[3]=='normal' else []), c
assert c['env']['WINEDLLOVERRIDES']=='d3d12,d3d12core,dxgi,d3d11,d3d10core=n,b'
from pathlib import Path
base=Path(sys.argv[1]).parent
proton=base/'home/.local/share/Steam/compatibilitytools.d/GE-Proton11-14/files'
assert c['runtime']=={
 'WINESERVER': str(proton/'bin/wineserver'),
 'WINEDLLPATH': str(proton/'lib/vkd3d')+':'+str(proton/'lib/wine'),
 'LD_LIBRARY_PATH': str(proton/'lib/x86_64-linux-gnu')+':'+str(proton/'lib/i386-linux-gnu'),
 'WINEPREFIX': str(base/'data/pfx')}
PYTEST
    ! grep -q 'BCPack decoding unavailable' "$T/stderr"
  done
}
bash -n "$TOOL/scarlight"
version 11.14.18
no_provider
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE"
refuse "SCARLIGHT_BCPACK_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=relative" "SCARLIGHT_BCPACK_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=bad"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=${HASH/a/g}"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE\\bad" "SCARLIGHT_BCPACK_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_DLL=$DLL"
refuse "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_DLL=relative.dll" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=bad"
refuse "SCARLIGHT_BCPACK_DLL=$DLL:bad" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_DLL=$T/unsafe,name.dll" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_DLL=$T/d3d12.dll" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=$HASH" \
  "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=$HASH" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH"
refuse "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH" "WINEDLLOVERRIDES=Decoder.DLL=b"
refuse "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH" "WINEDLLOVERRIDES=*=b"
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
for mode in dry normal; do
  dry=()
  [ "$mode" = dry ] && dry=(SCARLIGHT_DRY_RUN=1)
  invoke "${dry[@]}" "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH" \
    "WINEDLLOVERRIDES=other=n,b" bash "$TOOL/scarlight" run "$T/generated executable" --execute 'title arg'
  python3 - "$T/call.json" "$T/generated executable" "$DLL" "$HASH" "$mode" <<'PY'
import json, sys
call = json.load(open(sys.argv[1]))
game = 'Z:' + sys.argv[2].replace('/', '\\')
dll = 'Z:' + sys.argv[3].replace('/', '\\')
expected = ['run', game] + (['--execute'] if sys.argv[5] == 'normal' else [])
expected += ['--require-bcpack-provider', '--bcpack-dll', dll,
             '--bcpack-dll-blake3', sys.argv[4], '--', '--execute', 'title arg']
assert call['argv'][1:] == expected, call['argv']
assert call['env']['WINEDLLOVERRIDES'] == 'd3d12,d3d12core,dxgi,d3d11,d3d10core=n,b;other=n,b;decoder=n'
PY
done
# The packaged config is sourced as shell, including unexported quoted values.
printf "SCARLIGHT_BCPACK_DLL='%s'\nSCARLIGHT_BCPACK_DLL_BLAKE3='%s'\nEXTRA_ENV='WINEDLLOVERRIDES=extra=b'\n" "$DLL" "$HASH" > "$TOOL/scarlight.conf"
invoke "WINEDLLOVERRIDES=other=n" bash "$TOOL/scarlight" run "$T/generated executable"
python3 - "$T/call.json" "$DLL" "$HASH" <<'PY'
import json,sys
c=json.load(open(sys.argv[1]))
assert c['argv'][4:] == ['--require-bcpack-provider', '--bcpack-dll', 'Z:' + sys.argv[2].replace('/', '\\'), '--bcpack-dll-blake3', sys.argv[3]]
assert c['env']['WINEDLLOVERRIDES'] == 'd3d12,d3d12core,dxgi,d3d11,d3d10core=n,b;other=n;extra=b;decoder=n'
PY
printf "SCARLIGHT_BCPACK_DLL='%s'\nSCARLIGHT_BCPACK_DLL_BLAKE3='%s'\nEXTRA_ENV='WINEDLLOVERRIDES=decoder=b'\n" "$DLL" "$HASH" > "$TOOL/scarlight.conf"
refuse
rm -f "$TOOL/scarlight.conf"
# The same provider-aware wrapper must not silently drop options after renumbering.
for v in 11.14.12 11.14.17 11.14.18 11.14.19 untagged; do
  if [ "$v" = untagged ]; then rm -f "$TOOL/VERSION"; else version "$v"; fi
  no_provider
  refuse "SCARLIGHT_BCPACK_DLL=$DLL"
  refuse "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH" "WINEDLLOVERRIDES=decoder=b"
  invoke "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_DLL_BLAKE3=$HASH" bash "$TOOL/scarlight" run "$T/generated executable" --execute
  python3 - "$T/call.json" "$DLL" "$HASH" <<'PYTEST'
import json,sys
c=json.load(open(sys.argv[1]))
assert c['argv'][1]=='run'
assert c['argv'][3:]==['--execute','--require-bcpack-provider','--bcpack-dll','Z:' + sys.argv[2].replace('/', chr(92)),'--bcpack-dll-blake3',sys.argv[3],'--','--execute']
assert c['env']['WINEDLLOVERRIDES'].endswith(';decoder=n')
PYTEST
  invoke SCARLIGHT_DRY_RUN=1 "SCARLIGHT_BCPACK_TABLES=$TABLE" "SCARLIGHT_BCPACK_BLAKE3=$HASH" bash "$TOOL/scarlight" run "$T/generated executable"
  python3 - "$T/call.json" "$TABLE" "$HASH" <<'PYTEST'
import json,sys
c=json.load(open(sys.argv[1]))
assert c['argv'][3:]==['--require-bcpack-tables','--bcpack-tables','Z:' + sys.argv[2].replace('/',chr(92)),'--bcpack-tables-blake3',sys.argv[3]]
PYTEST
done

version 11.14.18
invoke "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_TABLES=$TABLE" bash "$TOOL/scarlight" --print
grep -q '^proton=' "$T/stdout"
invoke "SCARLIGHT_BCPACK_DLL=$DLL" "SCARLIGHT_BCPACK_TABLES=$TABLE" bash "$TOOL/scarlight" getcompatpath 'generated path'
python3 - "$T/call.json" <<'PY'
import json,sys
assert json.load(open(sys.argv[1]))['argv'] == ['winepath', '-w', 'generated path']
PY
invoke "SCARLIGHT_BCPACK_DLL=$DLL" bash "$TOOL/scarlight" getnativepath 'generated path'
python3 - "$T/call.json" <<'PY'
import json,sys
assert json.load(open(sys.argv[1]))['argv'] == ['winepath', '-u', 'generated path']
PY
invoke "SCARLIGHT_BCPACK_DLL=$DLL" bash "$TOOL/scarlight" waitforexit
grep -qx -- '-w' "$T/call.json"
if invoke bash "$TOOL/scarlight" --help; then
  echo 'unexpected help behavior change' >&2; exit 1
fi
grep -q 'unknown verb' "$T/stderr"
python3 - "$T/data/scarlight.log" "$TABLE" "$HASH" "$DLL" <<'PY'
import sys
log=open(sys.argv[1]).read()
assert sys.argv[2] not in log and sys.argv[2].replace('/', '\\') not in log
assert sys.argv[3] not in log
assert sys.argv[4] not in log and sys.argv[4].replace('/', '\\') not in log
PY
echo 'generated wrapper seam checks passed'
