#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
# cc-rs and rustc use a four-part target name. Zig uses a three-part name and
# supplies the musl startup objects itself, including on hosts with no musl GCC.
set -eu
for arg do
    shift
    case "$arg" in
        --target=x86_64-unknown-linux-musl|--target=aarch64-unknown-linux-musl|-nostartfiles|-nodefaultlibs|-Wl,-O1) ;;
        -static-pie) set -- "$@" -static -pie ;;
        *) case "${arg##*/}" in
            rcrt1.o|crti.o|crtbeginS.o|crtendS.o|crtn.o) ;;
            *) set -- "$@" "$arg" ;;
        esac ;;
    esac
done
exec zig cc -target "${SHIRAZ_MUSL_ARCH:-$(uname -m)}-linux-musl" -O2 "$@"
