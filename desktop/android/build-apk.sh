#!/usr/bin/env bash
# Builds the Rust client as an Android APK (arm64-v8a): the library with cargo-ndk, then the package
# with Gradle. Needs the aarch64-linux-android Rust target, cargo-ndk, an NDK (ANDROID_NDK_HOME, or
# the newest under $ANDROID_HOME/ndk) and Java 17 or later. Prints the APK's path.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
jni="$here/apk/src/main/jniLibs"

cd "$here/.."
cargo ndk -t arm64-v8a --platform 28 -o "$jni" build --locked --release -p hermes-android

cd "$root"
apk="$here/apk/build/outputs/apk/debug/HermesLite-debug.apk"
# Packaged afresh: updated in place, the old library stays inside as dead space.
rm -f "$apk"
./gradlew --console=plain -q -p desktop/android/apk assembleDebug
echo "$apk"
