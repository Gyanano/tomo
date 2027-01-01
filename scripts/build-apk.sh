#!/bin/bash
# Builds the phone app for Android. Needs the Android SDK, an NDK, a JDK and the Rust target
# aarch64-linux-android.
#
#     bash scripts/build-apk.sh [--out-dir DIR]
#
# TOMO_PHONE_KEYS names a file with the key that signs it. Without one it is made in
# ~/.tomo-phone-keys; keep it, since a phone takes a newer version only with the same key.
set -euo pipefail
cd "$(dirname "$0")/.."
OUT="mobile/release"
[ "${1:-}" = "--out-dir" ] && OUT="$2"
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
export NDK_HOME="${NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)}"
export TOMO_PHONE_KEYS="${TOMO_PHONE_KEYS:-$HOME/.tomo-phone-keys/keys.properties}"
if [ ! -f "$TOMO_PHONE_KEYS" ]; then
  dir="$(dirname "$TOMO_PHONE_KEYS")"
  mkdir -p "$dir" && chmod 700 "$dir"
  word="$(openssl rand -hex 24)"
  keytool -genkeypair -keystore "$dir/tomo.jks" -storepass "$word" -keypass "$word" -alias tomo \
    -keyalg RSA -keysize 3072 -validity 20000 -dname "CN=Tomo" >/dev/null 2>&1
  (umask 077 && printf 'storeFile=%s\nstorePassword=%s\nkeyAlias=tomo\nkeyPassword=%s\n' "$dir/tomo.jks" "$word" "$word" > "$TOMO_PHONE_KEYS")
  echo "made a new key in $dir"
fi
pnpm --dir web run build:phone
(cd mobile && pnpm install --frozen-lockfile && pnpm tauri android build --apk --target aarch64)
version="$(sed -n 's/^version = "\(.*\)"/\1/p' mobile/src-tauri/Cargo.toml | head -1)"
mkdir -p "$OUT"
cp mobile/src-tauri/gen/android/app/build/outputs/apk/universal/release/app-universal-release.apk "$OUT/Tomo-$version-android.apk"
(cd "$OUT" && shasum -a 256 "Tomo-$version-android.apk")
