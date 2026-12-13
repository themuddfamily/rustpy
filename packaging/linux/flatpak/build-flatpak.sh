#!/usr/bin/env bash
# Builds the RustPy Flatpak (dev.rustpy.RustPy) on an Ubuntu 24.04 host, writes its licence
# evidence and installs it for the current user.
#
# Usage: packaging/linux/flatpak/build-flatpak.sh [--no-build] [--no-install] [--bundle]
#                                                 [flatpak-builder options...]
#   --no-build      package the executable that an earlier run of this script linked
#                   (<target dir>/<host triple>/release/rustpy and its link evidence)
#   --no-install    build into <target dir>/flatpak/repo without installing
#   --bundle        also write <target dir>/flatpak/RustPy-<version>-<arch>.flatpak, a
#                   single-file bundle for `flatpak install --user --bundle RustPy-....flatpak`
#
# The executable is not compiled inside the Flatpak SDK. Like the Snap, it is linked on the
# Ubuntu host by scripts/build-linux-release.sh, which retains the link evidence, with a
# run path to the unixODBC library (and the libltdl it loads) that the Flatpak carries as
# byte-identical copies of the host's Ubuntu package files. The manifest then only copies
# that staged tree into /app, unstripped and unchanged, on the GNOME runtime (whose C
# library is newer than Ubuntu 24.04's glibc 2.39). scripts/prepare-linux-native-evidence.py
# covers the result as it covers the .deb and the Snap: the Rust and Ubuntu toolchain
# objects linked into the executable and the exact Ubuntu source packages of the carried
# libraries. The runtime itself is not part of the bundle.
#
# Steps:
#   1. scripts/build-linux-release.sh with RUSTPY_RELEASE_LINK_ARGS (unless --no-build);
#   2. stage the /app tree in <target dir>/flatpak/app and write rustpy-app.json, the source
#      list of the manifest, next to it;
#   3. flatpak-builder (installs org.gnome.Platform and org.gnome.Sdk from Flathub when
#      missing; the flathub remote is added for the user if needed);
#   4. the licence evidence gate on the finished /app tree, then the bundle.
#
# Needs: the Rust toolchain, the Linux build headers (packaging/README.md), libodbc2 and
# libltdl7 (installed with unixodbc-dev), flatpak and flatpak-builder, network access for
# the runtime and the evidence sources, and the locked crates of all three lockfiles in
# the Cargo cache (cargo fetch --locked, also for qa/ and qa/fuzz/).
#
# Environment: CARGO_TARGET_DIR is honoured.
set -euo pipefail

usage() { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0"; }
die() { echo "build-flatpak: $*" >&2; exit 1; }

BUILD=1
INSTALL=1
BUNDLE=0
EXTRA=()
while (($#)); do
  case "$1" in
    --no-build) BUILD=0 ;;
    --no-install) INSTALL=0 ;;
    --bundle) BUNDLE=1 ;;
    -h|--help) usage; exit 0 ;;
    *) EXTRA+=("$1") ;;
  esac
  shift
done

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)"
cd "$ROOT"
python3 packaging/update-notices.py --check
APP_ID=dev.rustpy.RustPy
MANIFEST="packaging/linux/flatpak/$APP_ID.yml"
SOURCES="packaging/linux/flatpak/rustpy-app.json"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
[[ $TARGET_DIR == /* ]] || TARGET_DIR="$ROOT/$TARGET_DIR"
WORK="$TARGET_DIR/flatpak"
VERSION="$(awk -F'"' '/^\[/ { section = $0 } section == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' Cargo.toml)"
[[ -n $VERSION ]] || die "cannot read the [workspace.package] version from Cargo.toml"
TARGET="$(rustc -vV | sed -n 's/^host: //p')"
case "$TARGET" in
  x86_64-unknown-linux-gnu) ARCH=x86_64; MULTIARCH=x86_64-linux-gnu ;;
  aarch64-unknown-linux-gnu) ARCH=aarch64; MULTIARCH=aarch64-linux-gnu ;;
  *) die "unsupported host: $TARGET (the Flatpak packages an executable linked on this host)" ;;
esac
command -v flatpak-builder >/dev/null 2>&1 || die "flatpak-builder not found (sudo apt install flatpak flatpak-builder)"
# The carried libraries are the host's own Ubuntu package files: the evidence producer
# compares them with these paths and asks dpkg which source package built them.
LIBDIR="/usr/lib/$MULTIARCH"
for library in libodbc.so.2 libltdl.so.7; do
  [[ -f $LIBDIR/$library ]] || die "$LIBDIR/$library not found (sudo apt install libodbc2 libltdl7)"
done

# --- 1. the executable, linked with its run path and retained link evidence -----------
RUNPATH="\$ORIGIN/../lib/$MULTIARCH"
BINARY="$TARGET_DIR/$TARGET/release/rustpy"
if ((BUILD)); then
  RUSTPY_RELEASE_LINK_ARGS="-Wl,--disable-new-dtags,-rpath,$RUNPATH" scripts/build-linux-release.sh "$TARGET"
fi
[[ -x $BINARY ]] || die "no executable at $BINARY (run without --no-build)"
readelf -d "$BINARY" | grep -qF "Library rpath: [$RUNPATH]" ||
  die "$BINARY was not linked with the run path $RUNPATH (run without --no-build)"

# --- 2. the /app tree -------------------------------------------------------------------
APP="$WORK/app"
rm -rf -- "$APP"
mkdir -p -- "$APP/lib/$MULTIARCH"
install -Dm755 "$BINARY" "$APP/bin/rustpy"
strip --strip-debug "$APP/bin/rustpy"
for library in libodbc.so.2 libltdl.so.7; do
  # The soname link and the file it names, both unchanged.
  cp -a -- "$LIBDIR/$library" "$APP/lib/$MULTIARCH/"
  real="$(readlink -f -- "$LIBDIR/$library")"
  [[ $real == "$LIBDIR"/* ]] || die "$LIBDIR/$library points outside $LIBDIR"
  [[ -e $APP/lib/$MULTIARCH/$(basename -- "$real") ]] || cp -a -- "$real" "$APP/lib/$MULTIARCH/"
done
install -Dm644 THIRD-PARTY-NOTICES.txt "$APP/share/doc/rustpy/THIRD-PARTY-NOTICES.txt"
install -Dm644 LICENSE "$APP/share/doc/rustpy/LICENSE"
# Exported files must carry the application id in their names.
install -Dm644 packaging/linux/rustpy.desktop "$APP/share/applications/$APP_ID.desktop"
sed -i "s|^Icon=rustpy$|Icon=$APP_ID|" "$APP/share/applications/$APP_ID.desktop"
install -Dm644 packaging/linux/rustpy.svg "$APP/share/icons/hicolor/scalable/apps/$APP_ID.svg"
install -Dm644 packaging/linux/rustpy-mime.xml "$APP/share/mime/packages/$APP_ID.xml"
install -Dm644 packaging/linux/dev.rustpy.RustPy.metainfo.xml "$APP/share/metainfo/$APP_ID.metainfo.xml"
sed -i \
  -e "s|<launchable type=\"desktop-id\">rustpy.desktop</launchable>|<launchable type=\"desktop-id\">$APP_ID.desktop</launchable>|" \
  -e "s|<icon type=\"stock\">rustpy</icon>|<icon type=\"stock\">$APP_ID</icon>|" \
  "$APP/share/metainfo/$APP_ID.metainfo.xml"
grep -q "^Icon=$APP_ID$" "$APP/share/applications/$APP_ID.desktop" || die "cannot set the desktop entry's icon"
grep -q "<launchable type=\"desktop-id\">$APP_ID.desktop</launchable>" "$APP/share/metainfo/$APP_ID.metainfo.xml" ||
  die "cannot set the metainfo launchable"
python3 -c 'import json, sys; print(json.dumps([{"type": "dir", "path": sys.argv[1]}], indent=2))' "$APP" > "$SOURCES"

# --- 3. flatpak-builder -----------------------------------------------------------------
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
BUILD_DIR="$WORK/build-dir"
ARGS=(--arch="$ARCH" --user --force-clean --install-deps-from=flathub --state-dir="$WORK/state" --repo="$WORK/repo")
if ((INSTALL)); then
  ARGS+=(--install)
fi
flatpak-builder "${ARGS[@]}" ${EXTRA[@]+"${EXTRA[@]}"} "$BUILD_DIR" "$MANIFEST"
cmp -s -- "$APP/bin/rustpy" "$BUILD_DIR/files/bin/rustpy" || die "flatpak-builder changed the executable"

# --- 4. licence evidence, then the bundle -----------------------------------------------
# Corresponding source and licence evidence for the finished /app tree: published beside
# the Flatpak, not inside it.
unset RUSTPY_NATIVE_RUNTIME_MANIFEST
. packaging/linux/native-evidence.sh
linux_native_manifest "$TARGET_DIR" "$TARGET" "$BUILD_DIR/files/bin/rustpy" "$BUILD_DIR/files" flatpak
[[ -n ${RUSTPY_NATIVE_RUNTIME_MANIFEST:-} ]] || die "no link evidence for $BINARY (run without --no-build)"
EVIDENCE="$WORK/RustPy-$VERSION-$ARCH-flatpak-native-licenses.zip"
python3 packaging/stage-native-licenses.py --binary "$BUILD_DIR/files/bin/rustpy" --runtime-root "$BUILD_DIR/files" --output "$EVIDENCE"
echo "Licence evidence: $EVIDENCE"
if ((BUNDLE)); then
  BUNDLE_FILE="$WORK/RustPy-$VERSION-$ARCH.flatpak"
  flatpak build-bundle --arch="$ARCH" --runtime-repo=https://dl.flathub.org/repo/flathub.flatpakrepo "$WORK/repo" "$BUNDLE_FILE" "$APP_ID"
  echo "Flatpak bundle: $BUNDLE_FILE"
fi
if ((INSTALL)); then
  echo "Installed $APP_ID for this user: run it with 'flatpak run $APP_ID'."
fi
