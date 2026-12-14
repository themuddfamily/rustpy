#!/usr/bin/env bash
# Builds RustPy-<version>-<arch>.AppImage from target/release/rustpy.
#
# Usage: packaging/linux/build-appimage.sh [--no-build] [--no-strip] [--target TRIPLE] [--out DIR]
#   --no-build        package the existing release binary instead of running
#                     `cargo build --locked --release -p rustpy --features "${RUSTPY_RELEASE_FEATURES-native-web-preview}"` first
#   --no-strip        keep the debug info (the release profile has debug = 1)
#   --target TRIPLE   package target/TRIPLE/release/rustpy (e.g. aarch64-unknown-linux-gnu)
#                     for that architecture; appimagetool still runs on the host
#   --out DIR         output directory (default: <target dir>/appimage)
#
# Steps: build -> assemble DIR/RustPy.AppDir (AppRun, rustpy.desktop, rustpy.svg,
# .DirIcon, usr/bin/rustpy, usr/share/applications, usr/share/icons, the AppStream
# metadata in usr/share/metainfo, the AppImage runtime in usr/lib/rustpy/appimage-runtime)
# -> stage the licence evidence beside it -> DIR/RustPy-<version>-<arch>.AppImage with the
# pinned appimagetool, for the host architecture or the --target one.
#
# The AppImage runtime, the static executable in front of every AppImage, is built from
# the sources pinned in packaging/linux/appimage/runtime-sources.json by
# packaging/linux/appimage/build-runtime.sh (once, into <target dir>/appimage-runtime/<arch>),
# and its source and licence evidence joins the AppImage's licence bundle. appimagetool is
# the release pinned in the same file, downloaded once into <target dir>/appimagetool and
# verified by its SHA256.
#
# Environment:
#   CARGO_TARGET_DIR  where cargo puts the binary (default: target)
#   RUSTPY_NO_BUILD   1 has the effect of --no-build
#   APPIMAGETOOL      appimagetool executable to use instead of the pinned release
#   APPIMAGETOOL_RUNTIME_FILE, APPIMAGETOOL_RUNTIME_EVIDENCE
#                     a runtime built by build-runtime.sh and its evidence directory, instead
#                     of <target dir>/appimage-runtime/<arch>/{runtime,evidence} (required
#                     for a --target of another architecture)
#   RUSTPY_NATIVE_RUNTIME_MANIFEST
#                     a complete runtime manifest; otherwise it is produced from the link
#                     evidence of scripts/build-linux-release.sh
#
# No libraries are bundled: the AppImage needs a glibc at least as new as the build
# machine's and the host's X11/Wayland, xkbcommon and EGL/GL libraries (loaded at run time).
# The mandatory database backend also needs the host unixODBC driver manager
# (libodbc.so.2; Debian/Ubuntu libodbc2), even without native-web-preview.
# Building requires unixodbc-dev, not just the installed runtime package.
# The default native-web-preview feature additionally requires GTK3 and
# WebKitGTK 4.1 on the host; set RUSTPY_RELEASE_FEATURES='' for a build without it.
set -euo pipefail

usage() { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; }
die() { echo "build-appimage: $*" >&2; exit 1; }

BUILD=1
[[ ${RUSTPY_NO_BUILD:-0} != 1 ]] || BUILD=0
STRIP=1
TARGET=""
OUT=""
while (($#)); do
  case "$1" in
    --no-build) BUILD=0 ;;
    --no-strip) STRIP=0 ;;
    --target) (($# >= 2)) || die "--target needs a target triple"; TARGET="$2"; shift ;;
    --target=*) TARGET="${1#--target=}" ;;
    --out) (($# >= 2)) || die "--out needs a directory"; OUT="$2"; shift ;;
    --out=*) OUT="${1#--out=}" ;;
    -h|--help) usage; exit 0 ;;
    *) echo "build-appimage: unknown option: $1 (see --help)" >&2; exit 2 ;;
  esac
  shift
done
if [[ -n $OUT ]]; then
  mkdir -p -- "$OUT"
  OUT="$(cd -- "$OUT" && pwd)"
fi

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"
python3 packaging/update-notices.py --check

TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
OUT="${OUT:-$TARGET_DIR/appimage}"
VERSION="$(awk -F'"' '/^\[/ { section = $0 } section == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' Cargo.toml)"
[[ -n $VERSION ]] || die "cannot read the [workspace.package] version from Cargo.toml"
appimage_arch() { # $1: uname -m or the first part of a target triple
  case "$1" in
    x86_64|amd64) echo x86_64 ;;
    aarch64|arm64) echo aarch64 ;;
    armv7l|armv7|armhf) echo armhf ;;
    i386|i586|i686) echo i686 ;;
    *) die "unsupported architecture: $1" ;;
  esac
}
HOST_ARCH="$(appimage_arch "$(uname -m)")"
ARCH="$HOST_ARCH"
if [[ -n $TARGET ]]; then
  ARCH="$(appimage_arch "${TARGET%%-*}")"
fi

if ((BUILD)); then
  cargo build --locked --release -p rustpy --features "${RUSTPY_RELEASE_FEATURES-native-web-preview}" ${TARGET:+--target "$TARGET"}
fi
BIN="$TARGET_DIR/${TARGET:+$TARGET/}release/rustpy"
[[ -x $BIN ]] || die "release binary not found: $BIN (run without --no-build)"

# --- AppDir -----------------------------------------------------------------
APPDIR="$OUT/RustPy.AppDir"
rm -rf -- "$APPDIR"
install -d "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/scalable/apps" "$APPDIR/usr/share/metainfo"
install -m 755 "$BIN" "$APPDIR/usr/bin/rustpy"
install -Dm644 THIRD-PARTY-NOTICES.txt "$APPDIR/usr/share/doc/rustpy/THIRD-PARTY-NOTICES.txt"
install -Dm644 LICENSE "$APPDIR/usr/share/doc/rustpy/LICENSE"
STRIP_TOOL="strip"
if [[ $ARCH != "$HOST_ARCH" ]]; then
  STRIP_TOOL="${TARGET%%-*}-linux-gnu-strip"
fi
if ((STRIP)) && command -v "$STRIP_TOOL" >/dev/null 2>&1; then
  "$STRIP_TOOL" --strip-debug "$APPDIR/usr/bin/rustpy"
elif ((STRIP)); then
  echo "build-appimage: note: $STRIP_TOOL not found; the binary keeps its debug info" >&2
fi
install -m 644 packaging/linux/rustpy.desktop "$APPDIR/usr/share/applications/rustpy.desktop"
install -m 644 packaging/linux/rustpy.svg "$APPDIR/usr/share/icons/hicolor/scalable/apps/rustpy.svg"
# AppStream metadata for AppImage catalogs (its launchable is rustpy.desktop).
install -m 644 packaging/linux/dev.rustpy.RustPy.metainfo.xml "$APPDIR/usr/share/metainfo/dev.rustpy.RustPy.metainfo.xml"
# appimagetool wants the desktop file, and the icon named by its Icon= key, in the AppDir root.
install -m 644 packaging/linux/rustpy.desktop "$APPDIR/rustpy.desktop"
install -m 644 packaging/linux/rustpy.svg "$APPDIR/rustpy.svg"
ln -s rustpy.svg "$APPDIR/.DirIcon"
cat > "$APPDIR/AppRun" <<'APPRUN'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
export PATH="$HERE/usr/bin:$PATH"
exec "$HERE/usr/bin/rustpy" "$@"
APPRUN
chmod 755 "$APPDIR/AppRun"

# --- AppImage runtime and appimagetool ---------------------------------------
# The runtime is retained inside the AppDir too, so that the same manifest gate that
# covers the AppDir covers the bytes appimagetool puts in front of the image.
RUNTIME_FILE="${APPIMAGETOOL_RUNTIME_FILE:-}"
RUNTIME_EVIDENCE="${APPIMAGETOOL_RUNTIME_EVIDENCE:-}"
if [[ -z $RUNTIME_FILE ]]; then
  [[ -z $RUNTIME_EVIDENCE ]] || die "APPIMAGETOOL_RUNTIME_EVIDENCE needs APPIMAGETOOL_RUNTIME_FILE"
  [[ $ARCH == "$HOST_ARCH" ]] || die "set APPIMAGETOOL_RUNTIME_FILE and APPIMAGETOOL_RUNTIME_EVIDENCE to a runtime built for $ARCH"
  RUNTIME_DIR="$TARGET_DIR/appimage-runtime/$ARCH"
  if [[ ! -x $RUNTIME_DIR/runtime || ! -f $RUNTIME_DIR/evidence/bundled-evidence.json ]]; then
    packaging/linux/appimage/build-runtime.sh "$RUNTIME_DIR"
  fi
  RUNTIME_FILE="$RUNTIME_DIR/runtime"
  RUNTIME_EVIDENCE="$RUNTIME_DIR/evidence"
fi
[[ -f $RUNTIME_FILE && -f $RUNTIME_EVIDENCE/bundled-evidence.json ]] || die "the AppImage runtime or its evidence is missing: $RUNTIME_FILE, $RUNTIME_EVIDENCE"
RUNTIME_REL="usr/lib/rustpy/appimage-runtime"
install -Dm755 "$RUNTIME_FILE" "$APPDIR/$RUNTIME_REL"

TOOL="${APPIMAGETOOL:-}"
if [[ -z $TOOL ]]; then
  # Cached outside the output directory so release checksums never pick it up as an asset.
  TOOL="$(python3 scripts/prepare-appimage-runtime-evidence.py appimagetool --arch "$HOST_ARCH" --dest "$TARGET_DIR/appimagetool")"
fi
[[ -x $TOOL ]] || die "appimagetool is not executable: $TOOL"

# Corresponding source and licence evidence: published beside the AppImage, not inside it.
source packaging/linux/native-evidence.sh
linux_native_manifest "$TARGET_DIR" "$TARGET" "$APPDIR/usr/bin/rustpy" "$APPDIR" appimage "$RUNTIME_EVIDENCE"
python3 packaging/stage-native-licenses.py --binary "$APPDIR/usr/bin/rustpy" --runtime-root "$APPDIR" --required-native-file "$RUNTIME_REL" --output "$OUT/RustPy-$VERSION-$ARCH-AppImage-native-licenses.zip"

# APPIMAGE_EXTRACT_AND_RUN lets an AppImage-packaged appimagetool run without FUSE
# (containers, CI). --runtime-file forbids implicit runtime selection/download.
OUTFILE="$OUT/RustPy-$VERSION-$ARCH.AppImage"
rm -f -- "$OUTFILE"
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --runtime-file "$APPDIR/$RUNTIME_REL" --no-appstream "$APPDIR" "$OUTFILE"
echo "AppImage: $OUTFILE"
