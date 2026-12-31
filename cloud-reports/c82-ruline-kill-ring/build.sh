#!/bin/sh
# Run from the checkout root. Build private, statically linked test drivers
# so identical shared-library sonames cannot silently select the wrong editor.
set -eu
here=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
out=$PWD/target/c82
gnu=${GNU_PREFIX:-$out/gnu}
mkdir -p "$out"
if [ ! -f "$gnu/lib/libreadline.a" ]; then
    (
        cd "$out"
        file=readline_8.3.orig.tar.gz
        curl -fsSLO "https://deb.debian.org/debian/pool/main/r/readline/$file"
        echo "fe5383204467828cd495ee8d1d3c037a7eba1389c22bc6a041f627976f9061cc  $file" | sha256sum -c -
        tar xzf "$file"
        cd readline-8.3
        ./configure --disable-shared --prefix="$gnu"
        make -j3
        make install
    )
fi
cargo build --locked -p readline-abi --target-dir target
# A linker temporarily clears the executable bit. Stage the drivers before
# replacing them so a concurrent reader never sees a partial binary.
cc -Wall -Wextra -I"$gnu/include" "$here/driver.c" "$gnu/lib/libreadline.a" \
    -l:libtinfo.so.6 -o "$out/gnu-driver.$$"
cc -Wall -Wextra -Ireadline-abi/include "$here/driver.c" target/debug/libreadline.a \
    -ldl -lm -lpthread -o "$out/ruline-driver.$$"
mv "$out/gnu-driver.$$" "$out/gnu-driver"
mv "$out/ruline-driver.$$" "$out/ruline-driver"
