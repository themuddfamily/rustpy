#!/usr/bin/env bash
# Builds the macOS release executable for one architecture and retains its link evidence.
#
# Usage: scripts/build-macos-release.sh [TARGET]
#   TARGET   aarch64-apple-darwin or x86_64-apple-darwin (default: the host's); build each
#            architecture on a Mac of that architecture
#
# First builds the libraries the app carries (packaging/macos/build-native-libraries.sh),
# then links target/<TARGET>/release/rustpy against them, with the run path
# @executable_path/../Frameworks, through scripts/record-native-link.py, which keeps the
# linker command, its map and its -t trace and writes a link record with their SHA256
# values. scripts/prepare-macos-native-evidence.py inventory then attributes every linker
# input and runtime dependency. Everything packaging needs is left in
# <target dir>/macos-evidence/<TARGET>: the executable exactly as linked, the evidence and
# copies of the bundled libraries. packaging/macos/build-app.sh reads one such directory per
# architecture.
#
# Only reviewed native code is linked: the libraries built above, the native code of the
# locked crates and Apple's system libraries. pkg-config is disabled for the build so that
# nothing installed by Homebrew is picked up instead.
#
# Environment: CARGO_TARGET_DIR is honoured; RUSTPY_RELEASE_FEATURES replaces the default
# feature list (native-web-preview).
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
target="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$target" in
  aarch64-apple-darwin|x86_64-apple-darwin) ;;
  *) echo "build-macos-release: unsupported macOS target: $target" >&2; exit 2 ;;
esac
base="${CARGO_TARGET_DIR:-$root/target}"
[[ $base == /* ]] || base="$root/$base"

packaging/macos/build-native-libraries.sh "$target"
native="$base/macos-native/$target"
if command -v brew >/dev/null 2>&1 && compgen -G "$(brew --prefix)/lib/libodbc*.dylib" >/dev/null; then
  # odbc-sys searches Homebrew's lib directory before LIBRARY_PATH.
  echo "build-macos-release: Homebrew's unixODBC is installed and would be linked instead of the bundled one; run: brew uninstall --ignore-dependencies unixodbc" >&2
  exit 1
fi

proof="$base/macos-evidence/$target"
rm -rf -- "$proof"
mkdir -p -- "$proof"
map="$proof/rustpy.map"
commit="$(rustc -vV | sed -n 's/^commit-hash: //p')"
[[ $commit =~ ^[0-9a-f]{40}$ ]] || { echo 'build-macos-release: cannot read the rustc commit' >&2; exit 1; }

# rustc runs this in place of the C compiler driver for the final link only.
launcher="$proof/record-linker"
cat > "$launcher" <<LAUNCHER
#!/bin/sh
exec python3 '$root/scripts/record-native-link.py' --driver cc --directory '$proof' --link-map '$map' --rustc-commit $commit -- "\$@"
LAUNCHER
chmod 755 "$launcher"

MACOSX_DEPLOYMENT_TARGET="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["deployment_target"])' packaging/macos/native-libraries.json)"
export MACOSX_DEPLOYMENT_TARGET
export OPENSSL_DIR="$native" OPENSSL_NO_VENDOR=1 LIBRARY_PATH="$native/lib" PKG_CONFIG=/usr/bin/false
unset OPENSSL_STATIC OPENSSL_LIB_DIR OPENSSL_INCLUDE_DIR
# The executable is packaged exactly as linked: no debug information (dsymutil) and no
# stripping by rustc after the recorded link.
export CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=none
features="${RUSTPY_RELEASE_FEATURES-native-web-preview}"
cargo rustc --locked --release -p rustpy --bin rustpy --target "$target" ${features:+--features "$features"} -- \
  -C "linker=$launcher" -C "link-arg=-Wl,-map,$map" -C link-arg=-Wl,-t \
  -C 'link-arg=-Wl,-rpath,@executable_path/../Frameworks' -A linker_messages

binary="$base/$target/release/rustpy"
[[ -x $binary && -f $proof/link-record.json ]] || { echo 'build-macos-release: the link left no executable or link record' >&2; exit 1; }
cp -f -- "$binary" "$proof/rustpy"
python3 scripts/prepare-macos-native-evidence.py inventory --target "$target" --proof "$proof" --native "$native" --target-dir "$base"
echo "Release executable: $binary"
echo "Link evidence: $proof"
