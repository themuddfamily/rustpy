#!/usr/bin/env bash
# Builds the AppImage type 2 runtime for the host architecture from pinned sources, with
# the licence evidence that the AppImage's licence gate needs.
#
# Usage: packaging/linux/appimage/build-runtime.sh OUT_DIR
#
# Writes OUT_DIR/runtime (the static runtime that appimagetool puts in front of the
# AppImage) and OUT_DIR/evidence (its source archives, licence texts, link provenance and
# instructions, with bundled-evidence.json for
# scripts/prepare-linux-native-evidence.py --bundled-evidence). OUT_DIR/build is the
# scratch directory; downloads are kept in OUT_DIR/sources.
#
# The sources and their SHA256 are pinned in packaging/linux/appimage/runtime-sources.json:
# the runtime itself (AppImage/type2-runtime at a release commit) and the libraries it links
# statically (libfuse with upstream's patch, squashfuse, zstd, zlib, mimalloc), each built
# here. The C library is Ubuntu's musl (musl-gcc), whose exact Ubuntu source package, like
# GCC's for the compiler runtime objects, is retained by the evidence producer. Upstream
# builds the same sources with Alpine's packaged libraries instead, whose exact versions
# its releases do not record.
#
# Needs Ubuntu 24.04 with musl-tools, meson, ninja-build, cmake, autoconf, automake,
# libtool, pkg-config, make, linux-libc-dev and network access to the pinned URLs.
set -euo pipefail

(($# == 1)) || { sed -n '2,/^set -euo pipefail$/{/^set /d;s/^# \{0,1\}//;p;}' "$0" >&2; exit 2; }
die() { echo "build-runtime: $*" >&2; exit 1; }
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../../.." && pwd)"
mkdir -p -- "$1"
OUT="$(cd -- "$1" && pwd)"
for tool in musl-gcc meson ninja cmake autoreconf libtoolize pkg-config make dpkg-query strip; do
  command -v "$tool" >/dev/null 2>&1 || die "$tool is required (see --help)"
done
# Ubuntu's GCC defaults to outline atomics on aarch64, whose libgcc helper needs glibc's
# __getauxval; inline atomics keep the runtime free of it, as with upstream's Alpine build.
case "$(uname -m)" in
  x86_64) ARCH=x86_64; ARCH_CFLAGS='' ;;
  aarch64) ARCH=aarch64; ARCH_CFLAGS='-mno-outline-atomics' ;;
  *) die "unsupported architecture: $(uname -m)" ;;
esac
MULTIARCH="$(gcc -print-multiarch)"
[[ -d /usr/include/$MULTIARCH/asm && -d /usr/include/linux ]] || die 'the linux-libc-dev kernel headers are required'

BUILD="$OUT/build"
PREFIX="$BUILD/prefix"
rm -rf -- "$BUILD" "$OUT/evidence" "$OUT/runtime"
mkdir -p -- "$BUILD/src" "$PREFIX" "$OUT/sources"

declare -A ARCHIVE
while IFS=$'\t' read -r name path; do
  ARCHIVE[$name]=$path
done < <(python3 "$ROOT/scripts/prepare-appimage-runtime-evidence.py" fetch --dest "$OUT/sources")
for name in type2-runtime libfuse squashfuse zstd zlib mimalloc; do
  [[ -n ${ARCHIVE[$name]:-} ]] || die "no pinned source for $name"
  mkdir -p -- "$BUILD/src/$name"
  tar -xf "${ARCHIVE[$name]}" -C "$BUILD/src/$name" --strip-components=1
done

# musl-gcc drops /usr/include; the kernel UAPI headers (types and constants) come back
# through a directory of links, as musl's own build documentation suggests.
mkdir -p -- "$BUILD/kernel-headers"
ln -s /usr/include/linux /usr/include/asm-generic "$BUILD/kernel-headers/"
ln -s "/usr/include/$MULTIARCH/asm" "$BUILD/kernel-headers/asm"
export CC=musl-gcc
export CFLAGS="-ffunction-sections -fdata-sections -Os $ARCH_CFLAGS -isystem $BUILD/kernel-headers"
# Only the libraries built here are visible to pkg-config, never the host's.
export PKG_CONFIG_LIBDIR="$PREFIX/lib/pkgconfig"
unset PKG_CONFIG_PATH
JOBS="${CARGO_BUILD_JOBS:-2}"

(cd "$BUILD/src/zlib" && ./configure --static --prefix="$PREFIX" && make -j"$JOBS" && make install)
make -C "$BUILD/src/zstd/lib" -j"$JOBS" CC="$CC" CFLAGS="$CFLAGS" PREFIX="$PREFIX" install-static install-includes install-pc
cmake -S "$BUILD/src/mimalloc" -B "$BUILD/mimalloc" -DCMAKE_C_COMPILER="$CC" -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$PREFIX" -DCMAKE_INSTALL_LIBDIR=lib -DMI_BUILD_SHARED=OFF -DMI_BUILD_OBJECT=OFF \
  -DMI_BUILD_TESTS=OFF -DMI_LIBC_MUSL=ON -DMI_INSTALL_TOPLEVEL=ON
cmake --build "$BUILD/mimalloc" -j "$JOBS"
cmake --install "$BUILD/mimalloc"
(cd "$BUILD/src/libfuse" && patch -p1 < "$BUILD/src/type2-runtime/patches/libfuse/mount.c.diff")
meson setup "$BUILD/libfuse" "$BUILD/src/libfuse" --prefix="$PREFIX" --libdir=lib --default-library=static \
  -Dutils=false -Dexamples=false -Dtests=false -Duseroot=false -Dinitscriptdir= -Dudevrulesdir="$PREFIX/udev"
ninja -C "$BUILD/libfuse" -j "$JOBS" install
(cd "$BUILD/src/squashfuse" && ./autogen.sh \
  && ./configure --prefix="$PREFIX" --disable-shared --enable-static --with-zlib="$PREFIX" --with-zstd="$PREFIX" \
       --without-xz --without-lzo --without-lz4 LDFLAGS=-static PKG_CONFIG="pkg-config --static" \
  && make -j"$JOBS" && make install \
  && install -m644 ./*.h "$PREFIX/include/squashfuse/")
for library in libfuse3.a libsquashfuse.a libsquashfuse_ll.a libzstd.a libz.a libmimalloc.a; do
  [[ -f $PREFIX/lib/$library ]] || die "the build did not produce $library"
done

# The runtime, as upstream's src/runtime/Makefile and scripts/build-runtime.sh build it
# (without -Werror, which is for upstream's own compiler), with the linker's trace and map.
RUNTIME_SRC="$BUILD/src/type2-runtime/src/runtime"
COMMIT="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["runtime_sources"][0]["commit"])' "$ROOT/packaging/linux/appimage/runtime-sources.json")"
"$CC" -std=gnu99 -Os -D_FILE_OFFSET_BITS=64 -DGIT_COMMIT="\"https://github.com/AppImage/type2-runtime/commit/${COMMIT:0:7}\"" \
  -ffunction-sections -fdata-sections -Wall $ARCH_CFLAGS -isystem "$BUILD/kernel-headers" \
  -I"$PREFIX/include/squashfuse" -I"$PREFIX/include/fuse3" -I"$PREFIX/include" \
  -c "$RUNTIME_SRC/runtime.c" -o "$BUILD/runtime.o"
"$CC" -T "$RUNTIME_SRC/data_sections.ld" -Wl,--gc-sections -static-pie -o "$BUILD/runtime" "$BUILD/runtime.o" \
  -L"$PREFIX/lib" -lsquashfuse -lsquashfuse_ll -lzstd -lz -lfuse3 -lmimalloc \
  -Wl,--trace -Wl,-Map="$BUILD/runtime.map" > "$BUILD/link-trace.txt"
strip --strip-debug --strip-unneeded "$BUILD/runtime"
printf 'AI\002' | dd of="$BUILD/runtime" bs=1 count=3 seek=8 conv=notrunc status=none
file_info="$(file -b "$BUILD/runtime" 2>/dev/null || true)"
echo "AppImage runtime: $file_info"
[[ $file_info != *dynamically* || $file_info == *static-pie* ]] || die "the runtime is not static: $file_info"

python3 - "$BUILD/build-record.json" "$ARCH" <<'PYTHON'
import json, subprocess, sys
def run(*command):
    return subprocess.run(command, check=True, capture_output=True, text=True).stdout.strip()
packages = run('dpkg-query', '-W', '-f=${Package}\t${Version}\t${source:Package}\t${source:Version}\n',
               'musl', 'musl-dev', 'musl-tools', 'libgcc-13-dev', 'gcc-13', 'binutils', 'linux-libc-dev',
               'meson', 'ninja-build', 'autoconf', 'automake', 'libtool')
record = {'arch': sys.argv[2], 'compiler': run('musl-gcc', '--version').splitlines()[0],
          'linker': run('ld', '--version').splitlines()[0], 'cmake': run('cmake', '--version').splitlines()[0],
          'ubuntu_packages': [dict(zip(('package', 'version', 'source', 'source_version'), line.split('\t')))
                              for line in packages.splitlines()]}
open(sys.argv[1], 'w').write(json.dumps(record, indent=2) + '\n')
PYTHON

install -m755 "$BUILD/runtime" "$OUT/runtime"
python3 "$ROOT/scripts/prepare-appimage-runtime-evidence.py" evidence --runtime "$OUT/runtime" \
  --runtime-path usr/lib/rustpy/appimage-runtime --arch "$ARCH" --sources "$OUT/sources" \
  --link-trace "$BUILD/link-trace.txt" --link-map "$BUILD/runtime.map" --build-record "$BUILD/build-record.json" \
  --prefix "$PREFIX" --runtime-object "$BUILD/runtime.o" --build-dir "$BUILD" --output "$OUT/evidence" >/dev/null
echo "AppImage runtime: $OUT/runtime (evidence: $OUT/evidence)"
