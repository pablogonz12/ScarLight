#!/usr/bin/env bash
# Offline wrapper lifecycle test with a fake Wine process, no game execution.
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d "${TMPDIR:-/tmp}/scarlight-sampler.XXXXXXXX")"
trap 'rm -rf -- "$T"' EXIT
CT="$T/home/.local/share/Steam/compatibilitytools.d"
mkdir -p "$CT/Scarlight/files" "$CT/GE-Proton11-14/files/bin"
cp "$ROOT/tools/steam-compat/"{scarlight,sys-sampler.py,BASE} "$CT/Scarlight/"
printf fake > "$CT/Scarlight/files/victory-default.exe"
printf fake > "$T/title.exe"
cat > "$CT/GE-Proton11-14/files/bin/wine" <<'PY'
#!/usr/bin/env python3
import ctypes
import time
ctypes.CDLL(None).prctl(15, b'victory.exe', 0, 0, 0)
time.sleep(4)
PY
chmod +x "$CT/GE-Proton11-14/files/bin/wine"
export HOME="$T/home" STEAM_COMPAT_DATA_PATH="$T/data"
# Isolate from real user settings; mock Wine never opens the synthetic provider.
unset SCARLIGHT_BCPACK_DLL SCARLIGHT_BCPACK_DLL_BLAKE3
export SCARLIGHT_BCPACK_TABLES="$T/generated-provider-fixture"
export SCARLIGHT_BCPACK_BLAKE3="$(printf 'a%.0s' {1..64})"
bash "$CT/Scarlight/scarlight" --print > "$T/print" 2>&1
grep -q '^proton=' "$T/print"
bash "$CT/Scarlight/scarlight" run "$T/title.exe" > "$T/out" 2>&1 &
wrapper=$!
sleep 2
sampler=$(pgrep -P "$wrapper" -f sys-sampler.py)
[ -n "$sampler" ]
wait "$wrapper"
sleep 1
if kill -0 "$sampler" 2>/dev/null; then echo 'sampler still alive' >&2; exit 1; fi
python3 -B -I - "$T/data/scarlight.log" "$T/data/scarlight-sys.tsv" <<'PY'
import csv, sys
log = open(sys.argv[1]).read().splitlines()
with open(sys.argv[2]) as f:
    header = f.readline().rstrip('\n')
    assert header in log, header
    rows = list(csv.DictReader(f, delimiter='\t'))
assert len(rows) >= 2
assert any(r['game_pids'] and int(r['process_rss_kib']) > 0 for r in rows), rows
for name in ('utc', 'process_shmem_kib', 'process_swap_kib', 'cgroup_anon_bytes', 'mem_available_kib', 'swap_used_kib', 'pswpin_per_s', 'pgmajfault_per_s', 'psi_memory_full_delta_us', 'drm_gfx_ns', *(f'drm_{kind}_{space}_bytes' for kind in ('total', 'resident') for space in ('vram', 'gtt', 'cpu'))):
    assert name in rows[0], name
assert any(r['pswpin_per_s'] != '' for r in rows)
print('sampler lifecycle and columns OK:', len(rows), 'samples')
PY
SCARLIGHT_SAMPLER=0 bash "$CT/Scarlight/scarlight" run "$T/title.exe" > "$T/out" 2>&1
[ "$(grep -c ' ---- run ' "$T/data/scarlight-sys.tsv")" = 1 ]
echo 'opt-out OK'
cat > "$T/join.log" <<'EOF'
12:00:00 ---- run build=test
2026-11-28T12:00:05.000Z INFO frame times: 100 frames, p50 10 ms, p95 20 ms, p99 400 ms, max 500 ms; over 50/100/250/1000 ms: 1/1/1/0
2026-11-28T12:00:08.000Z INFO present gap 350 ms
EOF
printf '12:00:00 ---- run build=test\nutc\tmem_available_kib\n2026-11-28T12:00:04.000Z\t12345\n2026-11-28T12:00:08.000Z\t12340\n' > "$T/join.tsv"
python3 -I "$ROOT/tools/steam-compat/join-sampler.py" "$T/join.log" "$T/join.tsv" > "$T/join.out"
grep -q 'exact gap times unknown' "$T/join.out"
grep -q 'Present gap ending' "$T/join.out"
grep -q 'mem_available_kib=12345' "$T/join.out"
echo 'join OK'
python3 -B -I - "$ROOT/tools/steam-compat/sys-sampler.py" "$T" <<'PY'
import importlib.util, os, sys
spec = importlib.util.spec_from_file_location('sampler', sys.argv[1])
sampler = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sampler)
sampler.PROC = os.path.join(sys.argv[2], 'proc')
sampler.descendants = lambda root: ({123}, {123})
fdinfo = os.path.join(sampler.PROC, '123', 'fdinfo')
os.makedirs(fdinfo)
fixture = '''drm-client-id: 42
drm-pdev: 0000:03:00.0
drm-memory-vram: 1024 KiB
drm-total-vram: 1 MiB
drm-resident-vram: 512 KiB
drm-total-gtt: 2 MiB
drm-resident-gtt: 1 MiB
drm-total-cpu: 0
drm-resident-cpu: 0
drm-engine-gfx: 123 ns
'''
for fd in ('3', '4'):
    with open(os.path.join(fdinfo, fd), 'w') as f:
        f.write(fixture)
row, _ = sampler.sample(123, [], {}, None)
assert row['drm_vram_bytes'] == row['drm_total_vram_bytes'] == 1024**2
assert row['drm_resident_vram_bytes'] == 512 * 1024
assert row['drm_total_gtt_bytes'] == 2 * 1024**2
assert row['drm_resident_gtt_bytes'] == 1024**2
assert row['drm_gfx_ns'] == 123
print('DRM fdinfo units and duplicate clients OK')
PY
