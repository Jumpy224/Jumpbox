#!/usr/bin/env bash
# Compile the Rust half for each kind of phone. Needs the NDK (ANDROID_NDK_HOME) and:
#   rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
set -euo pipefail
cd "$(dirname "$0")/core"
bin=$(echo "${ANDROID_NDK_HOME:?set this to the NDK folder}"/toolchains/llvm/prebuilt/*/bin)
build() { # <rust target> <clang name> <folder in the APK>
  local env=${1//-/_}
  export "CC_$env=$bin/${2}29-clang" "AR_$env=$bin/llvm-ar"
  export "CARGO_TARGET_${env^^}_LINKER=$bin/${2}29-clang"
  # Newer phones use 16 KB memory pages.
  export "CARGO_TARGET_${env^^}_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"
  cargo build --release --locked --target "$1"
  mkdir -p "../app/src/main/jniLibs/$3"
  cp "target/$1/release/libjumpbox.so" "../app/src/main/jniLibs/$3/"
}
for abi in ${ABIS:-arm64-v8a armeabi-v7a x86_64}; do
  case $abi in
    arm64-v8a) build aarch64-linux-android aarch64-linux-android $abi ;;
    armeabi-v7a) build armv7-linux-androideabi armv7a-linux-androideabi $abi ;;
    x86_64) build x86_64-linux-android x86_64-linux-android $abi ;;
  esac
done
