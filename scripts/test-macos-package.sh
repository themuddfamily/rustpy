#!/usr/bin/env bash
# Acceptance checks for the macOS disk image.
#
# Usage: scripts/test-macos-package.sh DMG
#
# Mounts the disk image read-only and checks RustPy.app: the version and minimum macOS in
# Info.plist, the licence files, the code signature, that the executable and every bundled
# library hold arm64 and x86_64 code for that minimum macOS, and that they load nothing but
# macOS system libraries and the libraries in Contents/Frameworks (no Homebrew or
# /usr/local paths). It then moves Homebrew's OpenSSL, unixODBC and libtool kegs (and any
# other libssl, libcrypto, libodbc or libltdl in the Homebrew prefixes) aside and starts the
# executable and the command-line launcher (--version, --help) with a fresh configuration
# directory, recording which libraries dyld loads; on Apple silicon with Rosetta 2 the
# x86_64 code is started too. The moved files are put back on exit. Run this only on a
# disposable machine such as a hosted CI runner. It opens no window: GUI behaviour,
# Gatekeeper on a downloaded copy and upgrades are separate checks.
#
# Writes a summary to $RUSTPY_PACKAGE_ACCEPTANCE_DIR/macos-<host arch>.txt, with the tool
# outputs beside it, when that variable is set.
set -euo pipefail

(($# == 1)) || { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2; }
dmg="$(cd -- "$(dirname -- "$1")" && pwd)/$(basename -- "$1")"
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
version="$(awk -F'"' '/^\[/ { s = $0 } s == "[workspace.package]" && $1 ~ /^version *= *$/ { print $2; exit }' "$root/Cargo.toml")"
[[ -n $version ]] || { echo 'test-macos-package: cannot read the workspace version' >&2; exit 1; }
pins="$root/packaging/macos/native-libraries.json"
deployment="$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["deployment_target"])' "$pins")"
frameworks="$(python3 -c 'import json, sys; print(" ".join(sorted(n for l in json.load(open(sys.argv[1]))["libraries"] for n in l["dylibs"])))' "$pins")"
host="$(uname -m)"
work="$(mktemp -d "${TMPDIR:-/tmp}/rustpy-macos-acceptance.XXXXXX")"
work="$(cd -- "$work" && pwd -P)"
report="${RUSTPY_PACKAGE_ACCEPTANCE_DIR:-$work/report}"
mkdir -p -- "$report"
mount="$work/mount"
hidden="$work/hidden"
mounted=0
moved=()
cleanup() {
  local entry
  if ((mounted)); then hdiutil detach "$mount" -force >/dev/null 2>&1 || true; fi
  for entry in ${moved[@]+"${moved[@]}"}; do
    mv -- "$hidden/${entry//\//%}" "$entry" 2>/dev/null || sudo mv -- "$hidden/${entry//\//%}" "$entry" || true
  done
  rm -rf -- "$work"
}
trap cleanup EXIT
passed=()
fail() { echo "test-macos-package: FAILED: $*" >&2; exit 1; }
step() { echo "== $*"; }
note() { passed+=("$*"); }

step "Mount $(basename "$dmg")"
mkdir -p "$mount" "$hidden"
hdiutil attach -nobrowse -readonly -noautoopen -mountpoint "$mount" "$dmg" >/dev/null || fail "cannot mount $dmg"
mounted=1
app="$mount/RustPy.app"
exe="$app/Contents/MacOS/rustpy"
[[ -d $app && -x $exe ]] || fail "the disk image holds no RustPy.app with an executable"
[[ -L $mount/Applications ]] || fail "the disk image has no Applications link"
note "the disk image mounts read-only and holds RustPy.app and an Applications link"

step "Bundle metadata and licence files"
plist="$app/Contents/Info.plist"
[[ $(plutil -extract CFBundleExecutable raw "$plist") == rustpy ]] || fail "CFBundleExecutable is not rustpy"
[[ $(plutil -extract CFBundleShortVersionString raw "$plist") == "${version%%[-+]*}" ]] || fail "Info.plist does not carry version ${version%%[-+]*}"
[[ $(plutil -extract LSMinimumSystemVersion raw "$plist") == "$deployment" ]] || fail "LSMinimumSystemVersion is not $deployment"
for file in THIRD-PARTY-NOTICES.txt LICENSE; do
  [[ -s $app/Contents/Resources/$file ]] || fail "Contents/Resources/$file is missing"
done
grep -q 'OpenSSL and unixODBC shared libraries (macOS app)' "$app/Contents/Resources/THIRD-PARTY-NOTICES.txt" ||
  fail "THIRD-PARTY-NOTICES.txt lacks the notice of the bundled libraries"
note "Info.plist names rustpy, version ${version%%[-+]*} and macOS $deployment; LICENSE and THIRD-PARTY-NOTICES.txt (with the bundled libraries' notice) are present"

step "Code signature"
codesign --verify --deep --strict --verbose=2 "$app" > "$report/codesign-verify.txt" 2>&1 || { cat "$report/codesign-verify.txt" >&2; fail "codesign --verify --deep --strict"; }
codesign --display --verbose=2 "$app" > "$report/codesign-display.txt" 2>&1 || true
note "codesign --verify --deep --strict accepts the bundle (ad-hoc signature)"

step "Architectures, minimum macOS and library references"
actual="$(cd "$app/Contents/Frameworks" && ls | sort | tr '\n' ' ')"
[[ $actual == "$frameworks " ]] || fail "Contents/Frameworks holds '$actual', expected '$frameworks'"
: > "$report/otool-L.txt"
: > "$report/lipo-archs.txt"
for file in "$exe" "$app"/Contents/Frameworks/*.dylib; do
  name="${file#"$app"/}"
  archs="$(lipo -archs "$file")"
  echo "$name: $archs" >> "$report/lipo-archs.txt"
  [[ " $archs " == *" arm64 "* && " $archs " == *" x86_64 "* && $(echo $archs | wc -w) -eq 2 ]] ||
    fail "$name holds '$archs', not arm64 and x86_64"
  otool -arch all -L "$file" | tee -a "$report/otool-L.txt" | grep $'^\t' | while read -r dependency _; do
    case "$dependency" in
      /usr/lib/*|/System/Library/*) ;;
      @rpath/*) [[ -f $app/Contents/Frameworks/${dependency#@rpath/} ]] || fail "$name needs $dependency, which the app does not carry" ;;
      *) fail "$name loads $dependency, which is neither part of macOS nor of the app" ;;
    esac
  done
  minimums="$(otool -arch all -l "$file" | awk '$1 == "cmd" { build = ($2 == "LC_BUILD_VERSION") } build && $1 == "minos" { print $2 }' | sort -u | tr '\n' ' ')"
  [[ $minimums == "$deployment " ]] || fail "$name requires macOS '$minimums', not $deployment"
done
if grep -E '/opt/homebrew|/usr/local' "$report/otool-L.txt"; then fail "a Mach-O file refers to a Homebrew or /usr/local path"; fi
otool -arch all -l "$exe" | awk '$1 == "cmd" { rpath = ($2 == "LC_RPATH") } rpath && $1 == "path" { print $2 }' | sort -u > "$report/rpaths.txt"
[[ $(cat "$report/rpaths.txt") == '@executable_path/../Frameworks' ]] || fail "the executable's run paths are: $(tr '\n' ' ' < "$report/rpaths.txt")"
note "the executable and $frameworks are universal (arm64, x86_64), require macOS $deployment and load only /usr/lib, /System/Library and @rpath libraries carried in Contents/Frameworks (run path @executable_path/../Frameworks)"

step "Move Homebrew's OpenSSL, unixODBC and libtool aside"
hide() {
  local path=$1
  mv -- "$path" "$hidden/${path//\//%}" 2>/dev/null || sudo mv -- "$path" "$hidden/${path//\//%}"
  moved+=("$path")
  echo "moved aside: $path" >> "$report/hidden.txt"
}
: > "$report/hidden.txt"
for prefix in /opt/homebrew /usr/local; do
  for formula in openssl@3 openssl@1.1 openssl unixodbc libiodbc libtool; do
    if [[ -d $prefix/Cellar/$formula ]]; then hide "$prefix/Cellar/$formula"; fi
  done
done
for prefix in /opt/homebrew /usr/local; do
  for library in "$prefix"/lib/lib{ssl,crypto,odbc,odbcinst,ltdl}* "$prefix"/opt/*/lib/lib{ssl,crypto,odbc,odbcinst,ltdl}*; do
    # Dangling links into the moved kegs need no attention; real files are moved too.
    if [[ -e $library ]]; then hide "$library"; fi
  done
done
for prefix in /opt/homebrew /usr/local; do
  for library in "$prefix"/lib/lib{ssl,crypto,odbc,ltdl}* "$prefix"/opt/*/lib/lib{ssl,crypto,odbc,ltdl}*; do
    if [[ -e $library ]]; then fail "$library is still available"; fi
  done
done
note "Homebrew's OpenSSL, unixODBC and libtool were unavailable while RustPy ran: $(wc -l < "$report/hidden.txt" | tr -d ' ') paths moved aside"

step "Start the executable without a window"
# A fresh configuration directory per start: nothing reads the invoking user's settings.
# The time limit is kept by this shell, not by a system tool such as perl: macOS removes
# DYLD_* variables when it starts a protected system executable.
run_rustpy() {
  local label=$1 pid watcher status=0
  shift
  mkdir -p "$work/config-$label"
  RUSTPY_CONFIG_DIR="$work/config-$label" "$@" &
  pid=$!
  (sleep 60 && kill -9 "$pid") < /dev/null > /dev/null 2>&1 &
  watcher=$!
  wait "$pid" || status=$?
  kill "$watcher" 2> /dev/null || true
  return "$status"
}
check_cli() {
  local label=$1 text
  shift
  text="$(run_rustpy "$label" "$@" --version)" || fail "$label: --version did not run"
  [[ $text == "RustPy $version" ]] || fail "$label: unexpected version output: $text"
  run_rustpy "$label" "$@" --help > "$report/help-$label.txt" || fail "$label: --help did not run"
  grep -q rustpy "$report/help-$label.txt" || fail "$label: --help printed no usage"
}
check_cli "$host" "$exe"
note "Contents/MacOS/rustpy ($host) prints 'RustPy $version' for --version and its usage for --help"
check_cli launcher "$app/Contents/bin/rustpy"
note "the command-line launcher Contents/bin/rustpy starts the app's executable"
DYLD_PRINT_LIBRARIES=1 run_rustpy dyld "$exe" --version > /dev/null 2> "$report/dyld-$host.txt" || fail "rustpy --version with DYLD_PRINT_LIBRARIES failed"
for library in $frameworks; do
  grep -q "RustPy.app/Contents/Frameworks/$library\$" "$report/dyld-$host.txt" || fail "dyld did not load $library from the app"
done
if grep -E '/opt/homebrew|/usr/local' "$report/dyld-$host.txt"; then fail "dyld loaded a library from Homebrew or /usr/local"; fi
note "dyld loaded $frameworks from RustPy.app/Contents/Frameworks and nothing from /opt/homebrew or /usr/local"
if [[ $host == arm64 ]]; then
  if arch -x86_64 /usr/bin/true 2>/dev/null; then
    check_cli x86_64 arch -x86_64 "$exe"
    note "the x86_64 code prints the version and usage under Rosetta 2"
  else
    note "not checked here: the x86_64 code (no Rosetta 2 on this machine)"
  fi
fi

{
  echo "RustPy $version macOS disk image acceptance on $host (macOS $(sw_vers -productVersion))"
  echo "Disk image: $(basename "$dmg") $(shasum -a 256 "$dmg" | cut -d' ' -f1)"
  for item in "${passed[@]}"; do echo "- $item"; done
} | tee "$report/macos-$host.txt"
