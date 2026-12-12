#!/usr/bin/env bash
# Builds the Linux release executable and retains its linker evidence.
#
# Usage: scripts/build-linux-release.sh [TARGET]
#   TARGET   Rust target triple (default: the host's)
#
# The final link of target/<TARGET>/release/rustpy runs through
# scripts/record-native-link.py, which keeps the linker command, its map and its --trace
# output and writes a link record with their SHA256 values. They are left in
# <target dir>/linux-evidence/<TARGET>, beside a link to the executable as it was linked.
# The packaging recipes (build-tar.sh, build-deb.sh, build-rpm.sh with --no-build) read that
# directory to bind each package's licence evidence to the executable it ships; see
# packaging/linux/native-evidence.sh.
#
# Environment: CARGO_TARGET_DIR is honoured; RUSTPY_RELEASE_FEATURES replaces the default
# feature list (native-web-preview); RUSTPY_RELEASE_LINK_ARGS adds linker arguments,
# separated by spaces (the Snap sets a library search path for the libraries it carries).
set -euo pipefail

root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
target="${1:-$(rustc -vV | sed -n 's/^host: //p')}"
case "$target" in
  x86_64-unknown-linux-gnu|aarch64-unknown-linux-gnu) ;;
  *) echo "build-linux-release: unsupported Linux target: $target" >&2; exit 2 ;;
esac
base="${CARGO_TARGET_DIR:-$root/target}"
[[ $base == /* ]] || base="$root/$base"
proof="$base/linux-evidence/$target"
rm -rf -- "$proof"
mkdir -p -- "$proof"
map="$proof/rustpy.map"
commit="$(rustc -vV | sed -n 's/^commit-hash: //p')"
[[ $commit =~ ^[0-9a-f]{40}$ ]] || { echo 'build-linux-release: cannot read the rustc commit' >&2; exit 1; }

# rustc runs this in place of the C compiler driver for the final link only.
launcher="$proof/record-linker"
cat > "$launcher" <<LAUNCHER
#!/bin/sh
exec python3 '$root/scripts/record-native-link.py' --driver cc --directory '$proof' --link-map '$map' --rustc-commit $commit -- "\$@"
LAUNCHER
chmod 755 "$launcher"

features="${RUSTPY_RELEASE_FEATURES-native-web-preview}"
link_args=()
for argument in ${RUSTPY_RELEASE_LINK_ARGS:-}; do link_args+=(-C "link-arg=$argument"); done
cargo rustc --locked --release -p rustpy --bin rustpy --target "$target" ${features:+--features "$features"} -- \
  -C "linker=$launcher" -C "link-arg=-Wl,-Map=$map" -C link-arg=-Wl,--trace ${link_args[@]+"${link_args[@]}"}

binary="$base/$target/release/rustpy"
[[ -x $binary && -f $proof/link-record.json ]] || { echo 'build-linux-release: the link left no executable or link record' >&2; exit 1; }
# The packagers strip copies; this is the executable exactly as the recorded link wrote it.
ln -f -- "$binary" "$proof/rustpy" 2>/dev/null || cp -f -- "$binary" "$proof/rustpy"
python3 - "$proof" <<'PYTHON'
import hashlib
import json
from pathlib import Path
import sys

proof = Path(sys.argv[1])
record = json.loads((proof / 'link-record.json').read_text())
with (proof / 'rustpy').open('rb') as source:
    if hashlib.file_digest(source, 'sha256').hexdigest() != record['linked_binary_sha256']:
        raise SystemExit('build-linux-release: the executable differs from the recorded link output')
PYTHON
echo "Release executable: $binary"
echo "Link evidence: $proof"
