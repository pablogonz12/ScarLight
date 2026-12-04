#!/usr/bin/env bash
# Exercises the native launcher menus and printed launch plan, never Wine or a game.
set -euo pipefail
launcher=$(realpath -- "${1:-$(dirname -- "${BASH_SOURCE[0]}")/../scarlight}")
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
mkdir -p "$scratch/bin"
cat > "$scratch/bin/vulkaninfo" <<'VULKAN'
#!/bin/sh
printf '%s\n' 'GPU0:' '  driverName = radv' '  driverInfo = Mesa 26.0.0' \
  '  deviceName = Synthetic RADV' '  apiVersion = 1.3.0'
VULKAN
chmod +x "$scratch/bin/vulkaninfo"

test_preset() {
  local id=$1 supported=$2 previous=$3 menu=$4 expected_preset=$5 expected_rt=$6 expected_log=$7
  local home="$scratch/$id"
  local -a clean_env=(
    env -i "HOME=$home" "PATH=$scratch/bin:/usr/bin:/bin" LC_ALL=C TERM=dumb
    "SCARLIGHT_RT_SUPPORTED=$supported" "SCARLIGHT_TEST_LAUNCHER=$launcher"
  )
  mkdir -p "$home/.config/scarlight"
  printf 'RT=%s\n' "$previous" > "$home/.config/scarlight/previous.env"
  # Enter to leave system checks, 3 for Presets, select requested preset,
  # 5 to go back, then 7 to quit. No run or quick-setup choices are entered.
  printf '\n3\n%s\n5\n7\n' "$menu" |
    "${clean_env[@]}" timeout 15 script -qefc \
      'bash "$SCARLIGHT_TEST_LAUNCHER" --profile previous --ui select' /dev/null > "$home/menu.log"
  local last="$home/.config/scarlight/last.env"
  for setting in "PRESET=$expected_preset" "RT=$expected_rt" "LOG=$expected_log"; do
    if ! grep -Fxq -- "$setting" "$last"; then
      printf '%s: expected %s; saved %s\n' "$id" "$setting" "$(grep '^RT=' "$last")" >&2
      return 1
    fi
  done
  "${clean_env[@]}" bash "$launcher" --dry-run > "$home/plan.log"
  grep -Fq -- "VICTORY_LOG=$expected_log" "$home/plan.log"
  if [ "$expected_rt" = on ]; then
    grep -Fq -- 'VICTORY_RAYS=1' "$home/plan.log"
  elif grep -Fq -- 'VICTORY_RAYS=1' "$home/plan.log"; then
    printf '%s: the dry run still enables ray tracing\n' "$id" >&2
    return 1
  fi
  printf 'ok %s\n' "$id"
}

test_preset pic-supported   1 off 3 pic on  debug
test_preset pic-unsupported 0 off 3 pic off debug
test_preset play-restores   1 on  1 play off info
test_preset dev-restores    1 on  4 dev off  debug
test_preset pic-clears-old  0 on  3 pic off debug
