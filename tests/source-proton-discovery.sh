#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
export HOME="$tmp/home"
mkdir -p "$HOME" "$tmp/dlls"
printf 'synthetic\n' > "$tmp/victory.exe"
for f in d3d12.dll d3d12core.dll dxil.dll dxcompiler.dll; do
  printf 'synthetic\n' > "$tmp/dlls/$f"
done
base=$(cat "$root/tools/steam-compat/BASE")
dest="$tmp/tools with spaces"
make_proton() {
  mkdir -p "$dest/$1/files/bin"
  printf '#!/bin/sh\nexit 99\n' > "$dest/$1/files/bin/wine"
  chmod "$2" "$dest/$1/files/bin/wine"
}
run() {
  bash "$root/tools/steam-compat/install.sh" --dest "$dest" --exe "$tmp/victory.exe" --dlls "$tmp/dlls" "$@" > "$tmp/output" 2>&1
}
check() {
  local expected=$1
  ( source "$dest/Scarlight/scarlight.conf"; [[ $PROTON == "$expected" ]] )
}
make_proton "GE-Proton1-9" 755
make_proton "GE-Proton1-10 with spaces" 755
make_proton "GE-Proton999-99" 644
mkdir -p "$dest/Proton9999" "$dest/Proton99999/files/bin/wine"
ln -s "$tmp/missing-proton" "$dest/Proton999999"
if ! run; then cat "$tmp/output"; exit 1; fi
check "GE-Proton1-10 with spaces"
printf 'valid fallback selected despite incomplete newer tools\n'
rm -rf -- "$dest/Scarlight"
ln -s "$dest/GE-Proton1-9" "$dest/Proton200"
run
check Proton200
printf 'valid symlink selected\n'
rm -rf -- "$dest/Scarlight"
make_proton "$base" 755
run
check "$base"
printf 'preferred base retained\n'
printf 'PROTON=custom\n' > "$dest/Scarlight/scarlight.conf"
run --proton "GE-Proton1-9"
check custom
printf 'existing configuration retained\n'
rm -rf -- "$dest/Scarlight"
run --proton "GE-Proton1-9"
check "GE-Proton1-9"
printf 'explicit override retained\n'
rm -rf -- "$dest/Scarlight"
if run --proton "GE-Proton999-99"; then exit 1; fi
[[ ! -e "$dest/Scarlight" ]]
grep -F 'no Proton with Wine' "$tmp/output"
printf 'invalid explicit override rejected\n'
dest="$tmp/empty"
if run; then exit 1; fi
[[ ! -e "$dest/Scarlight" ]]
grep -F 'no Proton with Wine' "$tmp/output"
printf 'missing runtime rejected\n'

# A searchable directory named "wine" is not a Wine executable.
dest="$tmp/wine-directory"
make_proton "GE-Proton1-1" 755
mkdir -p "$dest/$base-x86_64/files/bin/wine"
run
check "GE-Proton1-1"
printf 'preferred Wine directory skipped\n'
rm -rf -- "$dest/Scarlight"
if run --proton "$base-x86_64"; then
  printf 'relative Wine directory accepted unexpectedly\n' >&2
  exit 1
fi
[[ ! -e "$dest/Scarlight" ]]
grep -F 'no Proton with Wine' "$tmp/output"
printf 'relative Wine directory rejected\n'
if run --proton "$dest/$base-x86_64"; then
  printf 'absolute Wine directory accepted unexpectedly\n' >&2
  exit 1
fi
[[ ! -e "$dest/Scarlight" ]]
grep -F 'no Wine at' "$tmp/output"
printf 'absolute Wine directory rejected\n'

# Steam's active root wins over a stale native default directory. Both contain
# usable Proton so a wrong choice would succeed but never show up in Steam.
native_default="$HOME/.local/share/Steam/compatibilitytools.d"
active_native="$HOME/relocated Steam/compatibilitytools.d"
mkdir -p "$HOME/.steam"
dest="$native_default"
make_proton "GE-Proton1-1" 755
dest="$active_native"
make_proton "GE-Proton1-2" 755
ln -s "$HOME/relocated Steam" "$HOME/.steam/root"
run_autodetect() {
  bash "$root/tools/steam-compat/install.sh" --exe "$tmp/victory.exe" --dlls "$tmp/dlls" > "$tmp/output" 2>&1
}
run_autodetect
if [[ ! -f "$active_native/Scarlight/compatibilitytool.vdf" || -e "$native_default/Scarlight" ]]; then
  printf 'autodetection did not install exclusively under the active Steam root\n' >&2
  cat "$tmp/output" >&2
  exit 1
fi
check "GE-Proton1-2"
printf 'active Steam root selected over stale default directory\n'

# Explicit destination still wins with both native roots available.
dest="$native_default"
run
check "GE-Proton1-1"
printf 'explicit destination overrides active Steam root\n'
rm -rf -- "$native_default/Scarlight"

# A missing (here, dangling) Steam root still permits the standard fallback.
rm -- "$HOME/.steam/root"
ln -s "$HOME/missing Steam" "$HOME/.steam/root"
run_autodetect
check "GE-Proton1-1"
printf 'default native install works without an active root\n'
