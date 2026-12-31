#!/bin/sh
# Run from the checkout root. Pass a built GNU Readline 8.3 static archive
# and a directory for the two PTY test binaries.
set -eu
here=$(dirname "$0")
gnu=${1:?GNU 8.3 libreadline.a}
out=${2:?output directory}
mkdir -p "$out"
cargo build --locked -p readline-abi
# The probe only needs the common ABI declared in ruline's headers.
compile() {
    cc -std=c11 -Wall -Wextra -Werror -Ireadline-abi/include "$here/driver.c" "$@"
}
compile "$gnu" -l:libtinfo.so.6 -o "$out/gnu"
compile "${CARGO_TARGET_DIR:-target}/debug/libreadline.a" -ldl -lpthread -lm -o "$out/ruline"
