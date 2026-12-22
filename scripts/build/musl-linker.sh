#!/usr/bin/env bash
# Dynamic-musl link driver for `--target x86_64-unknown-linux-musl`
# with `-C target-feature=-crt-static`.
#
# The musl target defaults to crt-static, which makes rustc drop cdylib
# crate types (the fr plugins are cdylibs loaded at runtime). Disabling
# crt-static keeps the host and the plugins dynamically linked against
# musl libc only; both must be built with the same flags.
#
# rustc passes `-lgcc_s` for the dynamic link, but musl-gcc on Debian
# ships no musl-built libgcc_s. Map that flag to the LLVM libunwind that
# the pinned toolchain already carries in the musl target's self-contained
# sysroot (the same unwinder the static musl target uses).
#
# Usage:
#   RUSTFLAGS="-C target-feature=-crt-static -C linker=$PWD/scripts/build/musl-linker.sh" \
#     cargo build --workspace --target x86_64-unknown-linux-musl

set -euo pipefail

libdir="$(rustc --print target-libdir --target x86_64-unknown-linux-musl)"
libunwind="$libdir/self-contained/libunwind.a"
if [ ! -f "$libunwind" ]; then
    echo "musl-linker: missing $libunwind (is the x86_64-unknown-linux-musl target installed?)" >&2
    exit 1
fi

cc="${FR_MUSL_CC:-musl-gcc}"
args=()
for arg in "$@"; do
    if [ "$arg" = "-lgcc_s" ]; then
        args+=("$libunwind")
    else
        args+=("$arg")
    fi
done
exec "$cc" "${args[@]}"
