#!/usr/bin/env bash
# Builds the shared libraries that RustPy.app carries, for one architecture (run on macOS).
#
# Usage: packaging/macos/build-native-libraries.sh TARGET
#   TARGET   aarch64-apple-darwin or x86_64-apple-darwin; must be the host's architecture
#
# OpenSSL (used by libssh2 for Git over SSH) and the unixODBC driver manager (with the
# libltdl it includes) are built from the upstream source archives pinned in
# packaging/macos/native-libraries.json, for the macOS version named there, so that the app
# needs neither Homebrew nor a newer macOS than it declares. The output goes to
# <target dir>/macos-native/TARGET:
#   lib/          libcrypto.3.dylib, libssl.3.dylib, libodbc.2.dylib (install names
#                 @rpath/<file>, ad-hoc signed) and the unversioned names the linker uses
#   include/      the OpenSSL headers
#   build-record.json  versions, source and file SHA256 values and the configure commands
# An existing output whose record matches this recipe and its files is reused (the release
# workflow caches it). scripts/build-macos-release.sh links RustPy against these files and
# packaging/macos/build-app.sh copies them into Contents/Frameworks.
#
# unixODBC looks for odbcinst.ini and odbc.ini in the etc directory of the architecture's
# Homebrew prefix (/opt/homebrew/etc on Apple silicon, /usr/local/etc on Intel), where
# Homebrew-installed ODBC drivers register; ODBCSYSINI overrides it.
set -euo pipefail

die() { echo "build-native-libraries: $*" >&2; exit 1; }
(($# == 1)) || die "usage: build-native-libraries.sh TARGET"
target=$1
case "$target" in
  aarch64-apple-darwin) arch=arm64 openssl_target=darwin64-arm64-cc prefix=/opt/homebrew ;;
  x86_64-apple-darwin) arch=x86_64 openssl_target=darwin64-x86_64-cc prefix=/usr/local ;;
  *) die "unsupported macOS target: $target" ;;
esac
[[ $(uname -s) == Darwin ]] || die "run this on macOS"
[[ $(uname -m) == "$arch" ]] || die "build $target on a native $arch Mac (Homebrew and configure tests need the host architecture)"

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$root"
evidence="$root/scripts/prepare-macos-native-evidence.py"
base="${CARGO_TARGET_DIR:-$root/target}"
[[ $base == /* ]] || base="$root/$base"
out="$base/macos-native/$target"
sources="$base/macos-native/sources"
if [[ -f $out/build-record.json ]] && python3 "$evidence" record-native --native "$out" --target "$target" --check; then
  echo "Reusing the native libraries in $out"
  exit 0
fi
rm -rf -- "$out"
mkdir -p -- "$out/lib" "$sources"

openssl_archive='' openssl_directory='' unixodbc_archive='' unixodbc_directory=''
while IFS=$'\t' read -r name directory archive; do
  case "$name" in
    OpenSSL) openssl_archive=$archive openssl_directory=$directory ;;
    unixODBC) unixodbc_archive=$archive unixodbc_directory=$directory ;;
    *) die "no build steps for $name" ;;
  esac
done < <(python3 "$evidence" fetch --output "$sources")
[[ -n $openssl_archive && -n $unixodbc_archive ]] || die "the pinned sources are incomplete"

MACOSX_DEPLOYMENT_TARGET="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["deployment_target"])' packaging/macos/native-libraries.json)"
export MACOSX_DEPLOYMENT_TARGET
jobs="$(sysctl -n hw.ncpu)"
work="$(mktemp -d "${TMPDIR:-/tmp}/rustpy-native.XXXXXX")"
trap 'rm -rf -- "$work"' EXIT
log="$out/configure-commands.txt"
: > "$log"

# --- OpenSSL: shared libraries only; no command-line tool, tests, documentation or modules.
openssl_configure=(./Configure "$openssl_target" shared no-module no-apps no-tests no-docs
  --prefix="$work/openssl-install" --libdir=lib --openssldir=/private/etc/ssl)
tar -xzf "$openssl_archive" -C "$work"
(
  cd "$work/$openssl_directory"
  "${openssl_configure[@]}"
  make -j"$jobs" build_libs
  make install_dev
)
printf 'OpenSSL: %s\n' "${openssl_configure[*]/$work\//\$WORK/}" >> "$log"
cp -R "$work/openssl-install/include" "$out/include"
cp "$work/openssl-install/lib/libcrypto.3.dylib" "$work/openssl-install/lib/libssl.3.dylib" "$out/lib/"

# --- unixODBC: the driver manager with its own libltdl, without readline (only isql uses it).
unixodbc_configure=(./configure --prefix="$prefix" --sysconfdir="$prefix/etc" --disable-static --enable-shared
  --with-included-ltdl --disable-readline --disable-editline --enable-iconv)
tar -xzf "$unixodbc_archive" -C "$work"
(
  cd "$work/$unixodbc_directory"
  "${unixodbc_configure[@]}"
  make -j"$jobs"
  make install DESTDIR="$work/unixodbc-stage"
)
printf 'unixODBC: %s\n' "${unixodbc_configure[*]}" >> "$log"
cp "$work/unixodbc-stage$prefix/lib/libodbc.2.dylib" "$out/lib/"

# Install names relative to the app's rpath (Contents/Frameworks), references between the
# libraries likewise; the edits invalidate the linker's signature, so sign them again.
for library in "$out"/lib/*.dylib; do
  name="$(basename "$library")"
  chmod 644 "$library"
  install_name_tool -id "@rpath/$name" "$library"
  otool -L "$library" | tail -n +2 | awk '{ print $1 }' | while read -r dependency; do
    case "$dependency" in
      /usr/lib/*|/System/Library/*|@rpath/*) ;;
      *)
        [[ -f $out/lib/$(basename "$dependency") ]] || die "$name needs $dependency, which is not built here"
        install_name_tool -change "$dependency" "@rpath/$(basename "$dependency")" "$library"
        ;;
    esac
  done
  codesign --force --sign - "$library"
done
ln -s libcrypto.3.dylib "$out/lib/libcrypto.dylib"
ln -s libssl.3.dylib "$out/lib/libssl.dylib"
ln -s libodbc.2.dylib "$out/lib/libodbc.dylib"

python3 "$evidence" record-native --native "$out" --target "$target"
echo "Native libraries: $out"
