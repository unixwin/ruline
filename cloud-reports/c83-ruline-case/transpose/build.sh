#!/bin/sh
# Linux, static archives to avoid libreadline.so.8 resolving to the other build.
# Run from the ruline source tree to test (which may be a different worktree).
set -eu
gnu=${1:?GNU 8.3 installation prefix}
out=${2:?output directory}
here=$(dirname "$0")
mkdir -p "$out"
cargo build --locked -p readline-abi
cc -Wall -Wextra -I"$gnu/include" "$here/driver.c" "$gnu/lib/libreadline.a" \
    -l:libtinfo.so.6 -o "$out/gnu-probe"
cc -Wall -Wextra -Ireadline-abi/include "$here/driver.c" \
    "${CARGO_TARGET_DIR:-target}/debug/libreadline.a" -ldl -lpthread -lm -o "$out/ruline-probe"
