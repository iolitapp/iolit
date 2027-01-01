#!/bin/sh
# Builds the Android engine library for phones and TVs into the app project.
# Needs ANDROID_NDK_HOME and the Rust targets named below.
# Usage: build_android_engine.sh [debug-abi ...]; default: all ABIs.
set -eu
cd "$(dirname "$0")/.."
: "${ANDROID_NDK_HOME:?set ANDROID_NDK_HOME to an Android NDK}"
api=26
case "$(uname -s)" in Darwin) host=darwin-x86_64 ;; *) host=linux-x86_64 ;; esac
bin="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$host/bin"
out=android/app/src/main/jniLibs
[ $# -gt 0 ] || set -- arm64-v8a armeabi-v7a x86_64
for abi; do
    case "$abi" in
        arm64-v8a) target=aarch64-linux-android clang=$target ;;
        armeabi-v7a) target=armv7-linux-androideabi clang=armv7a-linux-androideabi ;;
        x86_64) target=x86_64-linux-android clang=$target ;;
        *) echo "unknown ABI: $abi" >&2; exit 1 ;;
    esac
    low=$(echo "$target" | tr - _)
    up=$(echo "$low" | tr '[:lower:]' '[:upper:]')
    export "CC_$low=$bin/$clang$api-clang" "AR_$low=$bin/llvm-ar"
    export "CARGO_TARGET_${up}_LINKER=$bin/$clang$api-clang"
    # The library is published: no folders of this computer inside it.
    home=${CARGO_HOME:-$HOME/.cargo}
    export "CFLAGS_$low=-ffile-prefix-map=$home=/cargo"
    # Android 15 phones may use 16 KB memory pages. The flags are separated by
    # the unit character, because folder names may hold spaces.
    CARGO_ENCODED_RUSTFLAGS=$(printf '%s\037' -C link-arg=-Wl,-z,max-page-size=16384 \
        "--remap-path-prefix=$home=/cargo" "--remap-path-prefix=$PWD=/iolit")
    export CARGO_ENCODED_RUSTFLAGS="${CARGO_ENCODED_RUSTFLAGS%?}"
    cargo build --release --locked -p iolit-mobile --lib --bins --examples --target "$target"
    mkdir -p "$out/$abi"
    cp "${CARGO_TARGET_DIR:-target}/$target/release/libiolit_mobile.so" "$out/$abi/"
done
ls -l "$out"/*/*.so
