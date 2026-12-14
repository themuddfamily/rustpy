# Sourced by the Linux packaging recipes; not a command.
#
# linux_native_manifest TARGET_DIR TARGET BINARY RUNTIME_ROOT LABEL [BUNDLED_EVIDENCE_DIR]
#
# Provides RUSTPY_NATIVE_RUNTIME_MANIFEST, the linkage manifest that
# packaging/stage-native-licenses.py needs, for exactly the staged BINARY:
#   - a manifest that the caller already exported is left alone;
#   - otherwise, when scripts/build-linux-release.sh built the executable, its retained link
#     evidence (<target dir>/linux-evidence/<target>, or $RUSTPY_LINUX_LINK_EVIDENCE) is
#     turned into one by scripts/prepare-linux-native-evidence.py, in the LABEL
#     subdirectory of that evidence;
#   - with neither, nothing is exported and staging stops with its own message.
# RUNTIME_ROOT is the directory that holds BINARY and anything shipped beside it. The
# producer handles packages without bundled libraries and needs network access for the
# exact Ubuntu and Rust source archives. BUNDLED_EVIDENCE_DIR is the evidence of another
# native file under RUNTIME_ROOT (the AppImage runtime), merged into the manifest.
linux_native_manifest() {
  local target_dir=$1 target=$2 binary=$3 runtime_root=$4 label=$5 bundled=${6:-}
  [[ -z ${RUSTPY_NATIVE_RUNTIME_MANIFEST:-} ]] || return 0
  [[ -n $target ]] || target="$(rustc -vV | sed -n 's/^host: //p')"
  local proof="${RUSTPY_LINUX_LINK_EVIDENCE:-$target_dir/linux-evidence/$target}"
  [[ -f $proof/link-record.json ]] || return 0
  local output="$proof/$label"
  rm -rf -- "$output"
  python3 scripts/prepare-linux-native-evidence.py \
    --binary "$binary" --runtime-root "$runtime_root" \
    --linked-binary "$proof/rustpy" --link-map "$proof/rustpy.map" \
    --link-trace "$proof/link-trace.txt" --link-record "$proof/link-record.json" \
    --target-dir "$target_dir" --output "$output" ${bundled:+--bundled-evidence "$bundled"} >/dev/null
  export RUSTPY_NATIVE_RUNTIME_MANIFEST="$output/runtime-manifest.json"
}
