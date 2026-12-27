#!/usr/bin/env bash
# Builds build/wyss-console.apk with the SDK and NDK already installed; no Gradle and no downloads
# beyond the lockfiles. ABI=x86_64 makes the emulator's. The version is the minute of the last commit
# that touched the app: phones only take a higher one, so commit before building one to install.
set -euo pipefail
cd "$(dirname "$0")"
sdk="${ANDROID_HOME:-/mnt/hdd/Data/Proyectos/android/Android/Sdk}"
ndk="${ANDROID_NDK_HOME:-/mnt/hdd/android-ndk/ndk/27.3.13750724}"
export WYSS_KEYSTORE_PASS="${WYSS_KEYSTORE_PASS:-android}"
keystore="${WYSS_KEYSTORE:-$HOME/.android/debug.keystore}"
tools="$sdk/build-tools/35.0.0" platform="$sdk/platforms/android-35/android.jar" llvm="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
case "${ABI:=arm64-v8a}" in
    arm64-v8a) arch=aarch64 ;;
    x86_64) arch=x86_64 ;;
    *) echo "ABI desconocida: $ABI" >&2; exit 2 ;;
esac
code="${VERSION_CODE:-$(($(git log -1 --format=%ct -- . ../remote) / 60))}"
target="$arch-linux-android" clang="$llvm/$arch-linux-android26-clang"
export "CC_${arch}_linux_android=$clang" "AR_${arch}_linux_android=$llvm/llvm-ar"
export "CARGO_TARGET_${arch^^}_LINUX_ANDROID_LINKER=$clang" "CARGO_TARGET_${arch^^}_LINUX_ANDROID_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384 --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/../remote/target}"
(cd ../remote && cargo build --release --locked --lib --no-default-features --target "$target")
[[ -d node_modules ]] || pnpm install --frozen-lockfile
out="build/$ABI"; rm -rf "$out"; mkdir -p "$out/"{classes,web}
cp web/* "$out/web/"
cp node_modules/@xterm/xterm/lib/xterm.js node_modules/@xterm/xterm/css/xterm.css "$out/web/"
cp node_modules/@xterm/addon-fit/lib/addon-fit.js "$out/web/"
cp node_modules/jsqr/dist/jsQR.js "$out/web/jsqr.js"
"$tools/aapt2" compile --dir res -o "$out/res.zip"
"$tools/aapt2" link -o "$out/base.apk" --manifest AndroidManifest.xml --version-code "$code" -I "$platform" -A "$out/web" --java "$out" "$out/res.zip"
javac -Xlint:-options -nowarn --release 11 -cp "$platform" -d "$out/classes" java/dev/wyss/console/*.java "$out/dev/wyss/console/R.java"
"$tools/d8" --release --min-api 26 --lib "$platform" --output "$out" $(find "$out/classes" -name '*.class')
python3 -I - "$out" "$CARGO_TARGET_DIR/$target/release/libwyss_remote.so" "$ABI" <<'PY'
import sys, zipfile
out, lib, abi = sys.argv[1:]
with zipfile.ZipFile(f"{out}/base.apk", "a", zipfile.ZIP_DEFLATED) as z:
    z.write(f"{out}/classes.dex", "classes.dex")
    z.write(lib, f"lib/{abi}/libwyss_remote.so")
PY
"$tools/zipalign" -f -p 4 "$out/base.apk" "$out/aligned.apk"
"$tools/apksigner" sign --ks "$keystore" --ks-pass env:WYSS_KEYSTORE_PASS --out "$out/wyss-console.apk" "$out/aligned.apk"
"$tools/apksigner" verify "$out/wyss-console.apk"
echo "$code" > "$out/version"
ls -l "$out/wyss-console.apk"
