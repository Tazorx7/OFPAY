#!/usr/bin/env bash
#
# Build the bundled payment-engine-ffi libraries and an Android APK.
#
# Usage:
#   apps/mobile/tool/build_android.sh [--debug|--release] [--api-base-url URL]
#
# Defaults to a debug APK. The API base URL is compiled into the Flutter app
# with --dart-define=OFPAY_API_BASE_URL=...; release builds require an https://
# URL and a gitignored apps/mobile/android/key.properties signing config.
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: apps/mobile/tool/build_android.sh [options]

Options:
  --debug                 Build a debug APK (default)
  --release               Build a release APK (needs android/key.properties)
  --api-base-url URL      Compile OFPAY_API_BASE_URL into the app
  -h, --help              Show this help

Examples:
  apps/mobile/tool/build_android.sh
  apps/mobile/tool/build_android.sh --debug --api-base-url http://127.0.0.1:8080
  apps/mobile/tool/build_android.sh --release --api-base-url https://api.example.com
EOF
}

build_type="debug"
api_base_url=""

while (($#)); do
  case "$1" in
    --debug)
      build_type="debug"
      shift
      ;;
    --release)
      build_type="release"
      shift
      ;;
    --api-base-url)
      if (($# < 2)); then
        echo "error: --api-base-url needs a value" >&2
        exit 2
      fi
      api_base_url="$2"
      shift 2
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "error: unknown argument: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

if [[ "$build_type" == "release" && -z "$api_base_url" ]]; then
  echo "error: release builds require --api-base-url https://..." >&2
  exit 2
fi

if [[ "$build_type" == "release" && "$api_base_url" != https://* ]]; then
  echo "error: release builds require an https:// API base URL" >&2
  exit 2
fi

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
mobile_dir="$(cd "$script_dir/.." && pwd)"
repo_root="$(cd "$mobile_dir/../.." && pwd)"

for command_name in cargo flutter; do
  if ! command -v "$command_name" >/dev/null 2>&1; then
    echo "error: $command_name is not on PATH (see docs/DEVICE_TESTING.md)" >&2
    exit 1
  fi
done

if ! cargo ndk --version >/dev/null 2>&1; then
  echo "error: cargo-ndk is not installed (cargo install cargo-ndk --version 4.1.2 --locked)" >&2
  exit 1
fi

if [[ "$build_type" == "release" && ! -f "$mobile_dir/android/key.properties" ]]; then
  echo "error: release signing requires $mobile_dir/android/key.properties" >&2
  exit 1
fi

cd "$repo_root"
cargo ndk \
  -t arm64-v8a \
  -t armeabi-v7a \
  -t x86_64 \
  -o "$mobile_dir/android/app/src/main/jniLibs" \
  build -p payment-engine-ffi --release --locked

cd "$mobile_dir"
flutter pub get

flutter_args=(build apk "--$build_type")
if [[ -n "$api_base_url" ]]; then
  flutter_args+=("--dart-define=OFPAY_API_BASE_URL=$api_base_url")
fi

flutter "${flutter_args[@]}"

echo "APK: $mobile_dir/build/app/outputs/flutter-apk/app-$build_type.apk"
