#!/usr/bin/env bash
# usage: warm.sh <manifest> <package> <base> <head> <deps_only|warm> <test|check>
set -euo pipefail
manifest=$1 package=$2 base=$3 head=$4 state=$5 command=$6
export CARGO_PROFILE_DEV_DEBUG=0 CARGO_TERM_COLOR=never
case $state in
  warm) export CARGO_INCREMENTAL=1 ;;
  deps_only) export CARGO_INCREMENTAL=0 ;; # matches rust-cache
  *) echo "bad state: $state" >&2; exit 2 ;;
esac
case $command in
  test) build=(cargo test --no-run) ;;
  check) build=(cargo check --all-targets) ;;
  *) echo "bad command: $command" >&2; exit 2 ;;
esac
log=$(mktemp)
compiled() { grep -cE '^ +(Compiling|Checking) ' "$log" || true; }
timed() { # sets $seconds
  local start; start=$(date +%s%N)
  "${build[@]}" --locked --manifest-path "$manifest" >"$log" 2>&1 || { tail -40 "$log" >&2; exit 1; }
  seconds=$(awk -v n=$(( $(date +%s%N) - start )) 'BEGIN{printf "%.1f", n/1e9}')
}

git checkout -q "$base"; df -h .
cargo fetch --locked --manifest-path "$manifest"
timed; cold=$seconds
timed; [ "$(compiled)" = 0 ] || { echo "base is not fresh; measurement invalid" >&2; exit 1; }
[ "$state" = warm ] || cargo clean -p "$package" --manifest-path "$manifest"
git checkout -q "$head"
timed; [ "$(compiled)" -ge 1 ] || { echo "nothing rebuilt; measurement invalid" >&2; exit 1; }
df -h .
echo "BENCH,$package,$state,$command,$cold,$seconds,$(nproc),$(sed -n 's/^model name.*: //p' /proc/cpuinfo | head -1)"
