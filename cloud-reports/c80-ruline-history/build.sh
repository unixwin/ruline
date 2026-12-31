#!/bin/sh
# Usage: build.sh OUT GNU_8_3_libreadline.a RULINE_libreadline.a
set -eu
here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
mkdir -p "$1"
cc="${CC:-cc}"
"$cc" -std=c11 -Wall -Wextra -Werror -I"$here/../../readline-abi/include" \
    -c "$here/driver.c" -o "$1/driver.o"
"$cc" "$1/driver.o" "$2" -l:libtinfo.so.6 -o "$1/gnu"
"$cc" "$1/driver.o" "$3" -ldl -lpthread -lm -o "$1/ruline"
