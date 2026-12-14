#!/usr/bin/env bash
# Acceptance checks for the Linux release packages of the host architecture.
#
# Usage: scripts/test-linux-packages.sh ASSET_DIR
#   ASSET_DIR   directory holding the .tar.gz, .deb and .rpm of one build (and an AppImage
#               when one was built; RUSTPY_EXPECT_APPIMAGE=1 requires it)
#
# Checks the archive layout, the package metadata, and that the packaged executable starts
# and reports the workspace version from each package. The .deb is installed system-wide
# with apt (sudo) and removed again, so run this on a disposable machine such as a hosted
# CI runner, never on a workstation. It opens no window: GUI behaviour, desktop
# integration and upgrades from an older release are separate checks.
#
# Needs dpkg, apt, rpm, rpm2cpio and cpio. Writes a summary to
# $RUSTPY_PACKAGE_ACCEPTANCE_DIR/linux-<arch>.txt when that variable is set.
# With RUSTPY_RPM_TEST_IMAGE (an RPM-based container image such as
# registry.fedoraproject.org/fedora:latest) and Docker, the .rpm is also installed with
# dnf, started and removed inside a container of that image.
set -euo pipefail

(($# == 1)) || { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2; }
assets="$(cd -- "$1" && pwd)"
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(awk -F'"' '/^\[/ { s = $0 } s == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' "$root/Cargo.toml")"
[[ -n $version ]] || { echo 'test-linux-packages: cannot read the workspace version' >&2; exit 1; }
case "$(uname -m)" in
  x86_64) arch=x86_64; deb_arch=amd64 ;;
  aarch64) arch=aarch64; deb_arch=arm64 ;;
  *) echo "test-linux-packages: unsupported architecture $(uname -m)" >&2; exit 2 ;;
esac
work="$(mktemp -d "${TMPDIR:-/tmp}/rustpy-linux-acceptance.XXXXXX")"
installed=0
cleanup() {
  if ((installed)); then sudo apt-get remove -y rustpy >/dev/null 2>&1 || true; fi
  rm -rf -- "$work"
}
trap cleanup EXIT
passed=()

fail() { echo "test-linux-packages: FAILED: $*" >&2; exit 1; }
step() { echo "== $*"; }
# A fresh configuration directory per start: nothing reads the invoking user's settings.
run_rustpy() {
  local label=$1; shift
  mkdir -p "$work/config-$label"
  RUSTPY_CONFIG_DIR="$work/config-$label" timeout 60 "$@"
}
check_cli() {
  local label=$1; shift
  local text
  text="$(run_rustpy "$label" "$@" --version)" || fail "$label: --version did not run"
  [[ $text == "RustPy $version" ]] || fail "$label: unexpected version output: $text"
  run_rustpy "$label" "$@" --help | grep -q 'rustpy' || fail "$label: --help printed no usage"
}
one() {
  local pattern=$1 matches
  shopt -s nullglob
  matches=($pattern)
  shopt -u nullglob
  ((${#matches[@]} == 1)) || fail "expected exactly one file matching $pattern, found ${#matches[@]}"
  printf '%s\n' "${matches[0]}"
}

# --- tar archive: the updater contract is a top-level regular executable ---
step "tar archive"
archive="$(one "$assets/rustpy-$version-linux-$arch.tar.gz")"
members="$(tar -tzf "$archive" | LC_ALL=C sort | tr '\n' ' ')"
expected='LICENSE THIRD-PARTY-NOTICES.txt rustpy rustpy-mime.xml rustpy.desktop rustpy.svg '
[[ $members == "$expected" ]] || fail "unexpected archive members: $members"
mkdir "$work/tar"
tar -C "$work/tar" -xzf "$archive"
[[ -f $work/tar/rustpy && ! -L $work/tar/rustpy && -x $work/tar/rustpy ]] || fail 'archive executable is not a regular executable file'
[[ -s $work/tar/LICENSE && -s $work/tar/THIRD-PARTY-NOTICES.txt ]] || fail 'archive lacks its licence texts'
check_cli tar "$work/tar/rustpy"
passed+=("tar archive: layout, --version, --help")

# --- Debian package: metadata, system-wide install, removal ---
step "Debian package"
deb="$(one "$assets/rustpy_*_$deb_arch.deb")"
[[ $(dpkg-deb --field "$deb" Package) == rustpy ]] || fail 'unexpected .deb package name'
[[ $(dpkg-deb --field "$deb" Architecture) == "$deb_arch" ]] || fail 'unexpected .deb architecture'
deb_version="$(dpkg-deb --field "$deb" Version)"
[[ $deb_version == "${version//-/\~}"* ]] || fail "unexpected .deb version: $deb_version"
dpkg-deb --field "$deb" Depends | grep -q 'libc6' || fail '.deb has no C library dependency'
dpkg-deb --contents "$deb" | grep -q ' \./usr/bin/rustpy$' || fail '.deb does not install /usr/bin/rustpy'
command -v rustpy >/dev/null 2>&1 && fail 'a rustpy command is already on PATH; use a clean machine'
installed=1
sudo apt-get install -y --no-install-recommends "$deb" >"$work/apt-install.log" 2>&1 || { cat "$work/apt-install.log" >&2; fail '.deb installation failed'; }
[[ $(command -v rustpy) == /usr/bin/rustpy ]] || fail 'installed rustpy is not /usr/bin/rustpy'
check_cli deb rustpy
dpkg -L rustpy | grep -q '\.desktop$' || fail '.deb installs no desktop entry'
dpkg -L rustpy | grep -q 'THIRD-PARTY-NOTICES' || fail '.deb installs no third-party notices'
sudo apt-get remove -y rustpy >"$work/apt-remove.log" 2>&1 || { cat "$work/apt-remove.log" >&2; fail '.deb removal failed'; }
installed=0
[[ ! -e /usr/bin/rustpy ]] || fail '/usr/bin/rustpy remains after removal'
passed+=("Debian package: metadata, install, --version, --help, removal")

# --- RPM package: metadata and payload, and installation in a container when asked ---
step "RPM package"
rpm_file="$(one "$assets/rustpy-*.$arch.rpm")"
[[ $(rpm -qp --queryformat '%{NAME} %{ARCH}' "$rpm_file" 2>/dev/null) == "rustpy $arch" ]] || fail 'unexpected .rpm name or architecture'
[[ $(rpm -qp --queryformat '%{VERSION}' "$rpm_file" 2>/dev/null) == "${version//-/\~}" ]] || fail 'unexpected .rpm version'
rpm -qpl "$rpm_file" 2>/dev/null | grep -qx '/usr/bin/rustpy' || fail '.rpm does not install /usr/bin/rustpy'
mkdir "$work/rpm"
# rpm2cpio reports failure for cargo-generate-rpm packages after writing the whole
# payload; the extracted executable is what is checked.
(cd "$work/rpm" && { rpm2cpio "$rpm_file" || true; } | cpio -idm --quiet) || fail '.rpm payload cannot be extracted'
[[ -x $work/rpm/usr/bin/rustpy ]] || fail '.rpm payload has no executable /usr/bin/rustpy'
check_cli rpm "$work/rpm/usr/bin/rustpy"
passed+=("RPM package: metadata, payload --version, --help")
rpm_installed='RPM installation on an RPM-based system, '
if [[ -n ${RUSTPY_RPM_TEST_IMAGE:-} ]]; then
  step "RPM installation in $RUSTPY_RPM_TEST_IMAGE"
  docker run --rm -v "$assets:/packages:ro" -e "EXPECTED=RustPy $version" -e "PACKAGE=/packages/$(basename -- "$rpm_file")" \
    "$RUSTPY_RPM_TEST_IMAGE" sh -euc '
      dnf install -y "$PACKAGE" >/tmp/dnf-install.log 2>&1 || { cat /tmp/dnf-install.log >&2; exit 1; }
      [ "$(command -v rustpy)" = /usr/bin/rustpy ]
      text="$(RUSTPY_CONFIG_DIR=/tmp/rustpy-config rustpy --version)"
      [ "$text" = "$EXPECTED" ] || { echo "unexpected version output: $text" >&2; exit 1; }
      dnf remove -y rustpy >/tmp/dnf-remove.log 2>&1 || { cat /tmp/dnf-remove.log >&2; exit 1; }
      [ ! -e /usr/bin/rustpy ]
    ' || fail "RPM installation in $RUSTPY_RPM_TEST_IMAGE failed"
  passed+=("RPM package: dnf install, --version and removal in $RUSTPY_RPM_TEST_IMAGE")
  rpm_installed=''
fi

# --- AppImage, when this build made one (RUSTPY_EXPECT_APPIMAGE=1: it must have) ---
# Hosted runners have no FUSE: the runtime extracts itself instead of mounting the image.
shopt -s nullglob
appimages=("$assets"/RustPy-*-"$arch".AppImage)
shopt -u nullglob
if ((${#appimages[@]} == 0)) && [[ ${RUSTPY_EXPECT_APPIMAGE:-0} == 1 ]]; then
  fail "no AppImage for $arch in $assets"
fi
if ((${#appimages[@]})); then
  step "AppImage"
  appimage="$(one "$assets/RustPy-$version-$arch.AppImage")"
  # A private copy: the asset stays untouched, and extraction writes beside the working copy.
  mkdir "$work/appimage"
  install -m755 "$appimage" "$work/appimage/RustPy.AppImage"
  appimage="$work/appimage/RustPy.AppImage"
  TMPDIR="$work/appimage" check_cli appimage-extract-and-run "$appimage" --appimage-extract-and-run
  TMPDIR="$work/appimage" APPIMAGE_EXTRACT_AND_RUN=1 check_cli appimage-environment "$appimage"
  runtime_version="$("$appimage" --appimage-version 2>&1)" || fail 'AppImage: --appimage-version failed'
  [[ $runtime_version == *'type2-runtime/commit/'* ]] || fail "AppImage: unexpected runtime version: $runtime_version"
  (cd "$work/appimage" && ./RustPy.AppImage --appimage-extract >/dev/null) || fail 'AppImage: --appimage-extract failed'
  root="$work/appimage/squashfs-root"
  for file in AppRun rustpy.desktop usr/bin/rustpy usr/lib/rustpy/appimage-runtime \
      usr/share/doc/rustpy/LICENSE usr/share/doc/rustpy/THIRD-PARTY-NOTICES.txt; do
    [[ -s $root/$file ]] || fail "AppImage: $file is missing"
  done
  [[ -x $root/AppRun && -x $root/usr/bin/rustpy ]] || fail 'AppImage: AppRun or usr/bin/rustpy is not executable'
  check_cli appimage-extracted "$root/AppRun"
  # The runtime in front of the image is the retained, evidence-covered runtime file;
  # appimagetool only fills its reserved digest, update and signature sections.
  offset="$("$appimage" --appimage-offset)" || fail 'AppImage: --appimage-offset failed'
  python3 - "$appimage" "$offset" "$root/usr/lib/rustpy/appimage-runtime" <<'PYTHON' || fail 'AppImage: the runtime in front of the image differs from the retained runtime'
import struct, sys
image, offset, retained = open(sys.argv[1], 'rb').read(), int(sys.argv[2]), open(sys.argv[3], 'rb').read()
if offset != len(retained) or retained[:4] != b'\x7fELF' or retained[4] != 2 or retained[5] != 1:
    sys.exit(f'runtime size {len(retained)} differs from the image offset {offset}, or not a 64-bit LSB ELF')
header = image[:offset]
shoff, = struct.unpack_from('<Q', retained, 0x28)
shentsize, shnum, shstrndx = struct.unpack_from('<HHH', retained, 0x3a)
sections = [struct.unpack_from('<IIQQQQIIQQ', retained, shoff + index * shentsize) for index in range(shnum)]
names = sections[shstrndx]
strings = retained[names[4]:names[4] + names[5]]
reserved = {'.digest_md5', '.upd_info', '.sha256_sig', '.sig_key'}
mask = bytearray(len(retained))
seen = set()
for section in sections:
    name = strings[section[0]:strings.index(b'\0', section[0])].decode()
    if name in reserved and section[1] != 8:
        seen.add(name)
        mask[section[4]:section[4] + section[5]] = b'\1' * section[5]
if seen != reserved:
    sys.exit(f'runtime lacks reserved sections: {sorted(reserved - seen)}')
different = [index for index in range(offset) if header[index] != retained[index] and not mask[index]]
if different:
    sys.exit(f'{len(different)} bytes differ outside the reserved sections, first at {different[0]}')
PYTHON
  passed+=("AppImage: --appimage-extract-and-run and APPIMAGE_EXTRACT_AND_RUN --version, --help; --appimage-extract layout and AppRun --version, --help; runtime identical to the retained runtime outside its reserved sections")
fi

summary="RustPy $version Linux $arch package acceptance: passed
$(printf '  %s\n' "${passed[@]}")
Not covered: GUI start, desktop integration, ${rpm_installed}upgrades from an older release."
echo "$summary"
if [[ -n ${RUSTPY_PACKAGE_ACCEPTANCE_DIR:-} ]]; then
  mkdir -p -- "$RUSTPY_PACKAGE_ACCEPTANCE_DIR"
  printf '%s\n' "$summary" > "$RUSTPY_PACKAGE_ACCEPTANCE_DIR/linux-$arch.txt"
fi
