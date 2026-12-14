#!/usr/bin/env python3
"""Pinned inputs and licence evidence of the AppImage runtime.

Every RustPy AppImage starts with the AppImage type 2 runtime, a separate static
executable. packaging/linux/appimage/build-runtime.sh builds it from the sources pinned in
packaging/linux/appimage/runtime-sources.json with Ubuntu's musl C library (musl-tools)
and records the linker's --trace and map. This script:

  fetch --dest DIR             downloads and verifies the pinned runtime sources; prints
                               "NAME<TAB>PATH" for each
  appimagetool --arch A --dest DIR
                               downloads and verifies the pinned appimagetool for A and
                               prints its path
  evidence ...                 attributes every linker input of a built runtime to a pinned
                               source or to an Ubuntu package (musl, GCC), and writes an
                               evidence directory: the source archives, licence texts,
                               link provenance, build and replacement instructions and
                               bundled-evidence.json, which
                               scripts/prepare-linux-native-evidence.py --bundled-evidence
                               merges into the AppImage's runtime manifest (the Ubuntu source
                               packages are fetched there, once per build)
  notice --sources DIR --output FILE
                               renders packaging/NOTICE-appimage-runtime.txt from the pinned
                               archives and the installed musl-dev copyright file

The evidence is a producer inventory of what was linked, not a licence decision.
"""
import argparse
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[1]
PINS = ROOT / 'packaging/linux/appimage/runtime-sources.json'
SHA256 = re.compile(r'[0-9a-f]{64}')
# Ubuntu source packages whose static objects the runtime may contain.
UBUNTU_STATIC = re.compile(r'musl|gcc-[0-9]+')
RUNTIME_SOURCE = 'type2-runtime'


def load_linux_evidence():
    spec = importlib.util.spec_from_file_location('linux_native_evidence', ROOT / 'scripts/prepare-linux-native-evidence.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


LINUX = load_linux_evidence()
digest = LINUX.digest


def pins(path=PINS):
    data = json.loads(Path(path).read_text(encoding='utf-8'))
    names = set()
    for source in data['runtime_sources']:
        if (not re.fullmatch(r'[a-z0-9][a-z0-9_.-]*', source['name']) or source['name'] in names
                or not SHA256.fullmatch(source['sha256']) or not source['url'].startswith('https://')
                or Path(source['file']).name != source['file'] or not source['licenses']):
            raise ValueError(f'Invalid pinned runtime source: {source.get("name")}')
        names.add(source['name'])
    if RUNTIME_SOURCE not in names or not re.fullmatch(r'[0-9a-f]{40}', data['runtime_sources'][0].get('commit', '')):
        raise ValueError('The runtime sources must start with type2-runtime at a full commit')
    for arch, asset in data['appimagetool']['assets'].items():
        if not SHA256.fullmatch(asset['sha256']) or not asset['url'].startswith('https://'):
            raise ValueError(f'Invalid pinned appimagetool for {arch}')
    return data


def fetch(data, destination, downloads=None):
    downloads = downloads or LINUX.Downloads()
    result = {}
    for source in data['runtime_sources']:
        path = Path(destination) / source['file']
        result[source['name']] = downloads.file(source['url'], path, source['sha256'])
    return result


def appimagetool(data, arch, destination, downloads=None):
    assets = data['appimagetool']['assets']
    if arch not in assets:
        raise ValueError(f'No pinned appimagetool for {arch}')
    downloads = downloads or LINUX.Downloads()
    name = f'appimagetool-{data["appimagetool"]["version"]}-{arch}.AppImage'
    path = downloads.file(assets[arch]['url'], Path(destination) / name, assets[arch]['sha256'])
    path.chmod(0o755)
    return path


def archive_licenses(archive, names):
    """The listed licence files of an upstream archive: {name: bytes}, from its top directory."""
    found = {}
    with tarfile.open(archive) as source:
        for member in source.getmembers():
            parts = member.name.split('/', 1)
            if member.isfile() and len(parts) == 2 and parts[1] in names:
                found[parts[1]] = source.extractfile(member).read()
    missing = [name for name in names if name not in found]
    if missing:
        raise ValueError(f'{Path(archive).name} lacks its licence files: {", ".join(missing)}')
    return [(name, found[name]) for name in names]


def trace_inputs(text):
    """Absolute object/archive paths from GNU ld --trace output (archive members by archive)."""
    paths = []
    for line in text.splitlines():
        line = line.strip()
        if not line or ': ' in line:
            continue  # "/usr/bin/ld: mode elf_x86_64" and other diagnostics
        match = re.match(r'^\(?(/[^()\s]+)\)?', line)
        if not match:
            raise ValueError(f'Unrecognised linker trace line: {line}')
        path = match[1]
        if path.endswith('.ld'):
            continue  # the runtime's own linker script (data_sections.ld), retained in its source
        if re.search(r'\.so(?:\.[0-9]+)*$', path):
            raise ValueError(f'The AppImage runtime must be fully static, but links {path}')
        if not path.endswith(('.o', '.a')):
            raise ValueError(f'Unrecognised linker input: {path}')
        if path not in paths:
            paths.append(path)
    if not paths:
        raise ValueError('The linker trace names no inputs')
    return paths


def attribute(paths, data, prefix, runtime_object, owner=LINUX.package_owner):
    """Map every linker input to a pinned source or an Ubuntu package; refuse anything else."""
    libraries = {library: source['name'] for source in data['runtime_sources'] for library in source['libraries']}
    prefix = Path(prefix).resolve()
    pinned = {}
    ubuntu = {}
    for supplied in paths:
        path = Path(supplied).resolve()
        if path == Path(runtime_object).resolve():
            pinned.setdefault(RUNTIME_SOURCE, []).append(path.name)
        elif path.is_relative_to(prefix):
            if path.parent != prefix / 'lib' or path.name not in libraries:
                raise ValueError(f'Unexpected library in the runtime build prefix: {path.relative_to(prefix)}')
            pinned.setdefault(libraries[path.name], []).append(path.name)
        else:
            binary_package, source, version, copyright_file = owner(path.parent.resolve() / path.name)
            if not UBUNTU_STATIC.fullmatch(source):
                raise ValueError(f'Unreviewed static input of the AppImage runtime: {path} ({binary_package}, source {source})')
            entry = ubuntu.setdefault((source, version), {'binary_packages': set(), 'copyright': set(), 'inputs': []})
            entry['binary_packages'].add(binary_package)
            entry['copyright'].add(copyright_file)
            entry['inputs'].append(str(path))
    if RUNTIME_SOURCE not in pinned:
        raise ValueError('The linker trace does not contain the runtime object')
    if not any(source == 'musl' for source, _ in ubuntu):
        raise ValueError('The linker trace does not attribute the musl C library')
    return pinned, ubuntu


def clean_paths(text, replacements):
    for old, new in sorted(replacements, key=lambda pair: len(pair[0]), reverse=True):
        if old:
            text = text.replace(old, new)
    return text


BUILD_TEXT = '''How this AppImage runtime was built
====================================

The runtime is the AppImage type 2 runtime (src/runtime/runtime.c of
https://github.com/AppImage/type2-runtime at commit {commit}, release {release}),
built for {arch} by RustPy's packaging/linux/appimage/build-runtime.sh on Ubuntu 24.04
with the Ubuntu musl C library (musl-gcc from musl-tools, which drives the Ubuntu GCC).
That script and the pinned list packaging/linux/appimage/runtime-sources.json are in the
RustPy source repository at the revision of this release; build-record.json in this
evidence names the exact tool and package versions and the commands' flags.

Sources retained here (each verified against its pinned SHA256 before the build):
{sources}
Ubuntu source packages of the static C library and compiler runtime objects that were
linked (retained here as their exact .dsc, upstream and Debian archives):
{ubuntu}
Build steps (PREFIX is an empty staging directory; CC=musl-gcc; CFLAGS adds
-ffunction-sections -fdata-sections -Os, on aarch64 -mno-outline-atomics, and a directory
of links to the Ubuntu linux-libc-dev kernel UAPI headers, which provide type and constant
definitions only):
 1. zlib: ./configure --static --prefix=PREFIX; make; make install
 2. zstd: make -C lib install-static install-includes install-pc PREFIX=PREFIX
 3. mimalloc: cmake -DMI_BUILD_SHARED=OFF -DMI_BUILD_OBJECT=OFF -DMI_BUILD_TESTS=OFF
    -DMI_LIBC_MUSL=ON -DMI_INSTALL_TOPLEVEL=ON -DCMAKE_BUILD_TYPE=Release; build; install
 4. libfuse: apply type2-runtime's patches/libfuse/mount.c.diff; meson setup
    --default-library=static -Dutils=false -Dexamples=false -Dtests=false; ninja install
 5. squashfuse: ./autogen.sh; ./configure --disable-shared --enable-static
    --with-zlib=PREFIX --with-zstd=PREFIX --without-xz --without-lzo --without-lz4
    LDFLAGS=-static; make install; copy its *.h files into PREFIX/include/squashfuse
 6. runtime: compile runtime.c with -std=gnu99 -Os -D_FILE_OFFSET_BITS=64
    -DGIT_COMMIT="https://github.com/AppImage/type2-runtime/commit/{short}", link with
    -T data_sections.ld -Wl,--gc-sections -static-pie against -lsquashfuse
    -lsquashfuse_ll -lzstd -lz -lfuse3 -lmimalloc, strip --strip-debug --strip-unneeded,
    and write the AppImage magic bytes "AI\\x02" at file offset 8, as upstream's
    scripts/build-runtime.sh does.
link-trace.txt and link.map (build directories replaced by placeholders) list every
object and archive that went into the runtime; runtime-inputs.json attributes each.

appimagetool writes this runtime, unchanged except for the zero-filled .digest_md5,
.upd_info, .sha256_sig and .sig_key sections it may fill, in front of the AppImage's
SquashFS image, and the image also carries the same runtime file at
{runtime_path}.
'''

REPLACE_TEXT = '''Replacing the AppImage runtime or a library linked into it
==========================================================

The runtime is statically linked, so a modified library (for example libfuse, which is
LGPL-2.1) is used by relinking the runtime and putting the new runtime in front of the
unchanged application image:

 1. Unpack the retained source archives, modify the component you want to change, and
    rebuild the runtime with the steps of the build instructions (or with RustPy's
    packaging/linux/appimage/build-runtime.sh after replacing the archive and its
    SHA256 in packaging/linux/appimage/runtime-sources.json).
 2. Extract the AppImage without FUSE: ./RustPy-<version>-<arch>.AppImage --appimage-extract
    (this writes squashfs-root/). Optionally replace
    squashfs-root/{runtime_path} with the new runtime.
 3. Rebuild the AppImage with the new runtime:
    ARCH=<arch> appimagetool --runtime-file NEW-RUNTIME --no-appstream squashfs-root RustPy.AppImage
    (appimagetool {tool_version}, https://github.com/AppImage/appimagetool, commit {tool_commit}).
 4. Run the result; RustPy itself needs no relinking. Reverse engineering for debugging
    such modifications is permitted.
'''


def evidence(data, runtime, runtime_path, sources, trace, link_map, build_record, prefix, runtime_object,
             output, arch, owner=LINUX.package_owner, build_dir=None):
    output = Path(output)
    if output.exists() and any(output.iterdir()):
        raise ValueError('Evidence output directory must be empty')
    output.mkdir(parents=True, exist_ok=True)
    runtime = Path(runtime)
    with runtime.open('rb') as stream:
        header = stream.read(11)
    if header[:4] != b'\x7fELF' or header[8:11] != b'AI\x02':
        raise ValueError('The runtime is not an ELF file with the AppImage type 2 magic bytes')
    pinned, ubuntu = attribute(trace_inputs(Path(trace).read_text()), data, prefix, runtime_object, owner)
    retained_sources = {}
    license_files = []
    source_lines = []
    for source in data['runtime_sources']:
        archive = Path(sources) / source['file']
        if digest(archive) != source['sha256']:
            raise ValueError(f'Source archive differs from its pinned SHA256: {source["file"]}')
        target = output / 'sources' / source['file']
        target.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(archive, target)
        retained_sources['sources/' + source['file']] = source['sha256']
        for name, text in archive_licenses(archive, source['licenses']):
            # Unique file names: the licence gate finds retained texts by file name.
            path = output / 'licenses' / source['name'] / (source['name'] + '-' + name)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text)
            license_files.append(path.relative_to(output).as_posix())
        source_lines.append(f' - {source["title"]} {source["version"]}: {source["url"]}\n'
                            f'   SHA256 {source["sha256"]}'
                            + ('' if source['name'] in pinned else ' (built; no object of it was linked)') + '\n')
    ubuntu_entries = []
    ubuntu_lines = []
    for (source, version), entry in sorted(ubuntu.items()):
        copies = []
        for index, copyright_file in enumerate(sorted(entry['copyright'])):
            path = output / 'licenses/ubuntu' / source / f'ubuntu-{source}-{index}-copyright'
            path.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(copyright_file, path)
            copies.append(path.relative_to(output).as_posix())
        license_files += copies
        ubuntu_entries.append({'source': source, 'version': version, 'binary_packages': sorted(entry['binary_packages']),
                               'copyright': copies})
        ubuntu_lines.append(f' - {source} {version} (binary packages {", ".join(sorted(entry["binary_packages"]))})\n')
    replacements = [(str(Path(prefix).resolve()), '$PREFIX'), (str(Path.home()), '$HOME')]
    if build_dir:
        replacements.append((str(Path(build_dir).resolve()), '$BUILD'))
    provenance = {}
    for name, path in (('link-trace.txt', trace), ('link.map', link_map), ('build-record.json', build_record)):
        target = output / 'provenance' / name
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(clean_paths(Path(path).read_text(), replacements))
        provenance[target.relative_to(output).as_posix()] = digest(target)
    inputs = output / 'provenance/runtime-inputs.json'
    inputs.write_text(json.dumps({'runtime_sha256': digest(runtime), 'pinned_sources': pinned,
                                  'ubuntu_packages': [{'source': source, 'version': version, 'inputs': entry['inputs']}
                                                      for (source, version), entry in sorted(ubuntu.items())]},
                                 indent=2) + '\n')
    provenance[inputs.relative_to(output).as_posix()] = digest(inputs)
    first = data['runtime_sources'][0]
    tool = data['appimagetool']
    instructions = output / 'instructions'
    instructions.mkdir()
    build_path = instructions / 'appimage-runtime-build.txt'
    build_path.write_text(BUILD_TEXT.format(commit=first['commit'], release=first['version'], arch=arch,
                                            short=first['commit'][:7], sources=''.join(source_lines),
                                            ubuntu=''.join(ubuntu_lines), runtime_path=runtime_path))
    replace_path = instructions / 'appimage-runtime-replace.txt'
    replace_path.write_text(REPLACE_TEXT.format(runtime_path=runtime_path, tool_version=tool['version'],
                                                tool_commit=tool['commit']))
    linked = ', '.join(f'{source["title"]} {source["version"]}' for source in data['runtime_sources'][1:]
                       if source['name'] in pinned)
    manifest = {
        'name': 'AppImage type 2 runtime',
        'version': (f'{first["version"]} (commit {first["commit"]}) for {arch}, statically linked with {linked}, '
                    + ', '.join(f'Ubuntu {source} {version}' for source, version in sorted(ubuntu))),
        'files': {runtime_path: digest(runtime)},
        'license_files': license_files,
        'source_archives': retained_sources,
        'provenance_files': provenance,
        'build_instructions': build_path.relative_to(output).as_posix(),
        'replacement_instructions': replace_path.relative_to(output).as_posix(),
        'ubuntu_sources': ubuntu_entries,
    }
    (output / 'bundled-evidence.json').write_text(json.dumps(manifest, indent=2) + '\n')
    return manifest


def notice(data, sources, host_root=Path('/')):
    rendered = ['AppImage runtime (AppImage packages)\n\n'
                'Every RustPy AppImage starts with the AppImage type 2 runtime, a separate static\n'
                'executable that mounts or extracts the application image. RustPy builds it from\n'
                'source for each release, from the sources pinned in\n'
                'packaging/linux/appimage/runtime-sources.json, with the Ubuntu musl C library. It\n'
                'statically links the libraries below, the musl C library and GCC runtime support\n'
                'code; the GCC terms are under "GNU C Library and GCC runtime (Linux builds)". The\n'
                "exact sources, with build and replacement instructions, are part of the AppImage's\n"
                'native licence evidence, published next to it (see the start of this file).\n'
                'Generated by scripts/prepare-appimage-runtime-evidence.py notice.\n']
    for source in data['runtime_sources']:
        archive = Path(sources) / source['file']
        if digest(archive) != source['sha256']:
            raise ValueError(f'Source archive differs from its pinned SHA256: {source["file"]}')
        for name, text in archive_licenses(archive, source['licenses']):
            text = text.decode('utf-8')
            rendered.append(f'\nComponent: {source["title"]} {source["version"]} ({name})\n' + '-' * 72 + '\n'
                            + text + ('' if text.endswith('\n') else '\n'))
    copyright_file = Path(host_root) / 'usr/share/doc/musl-dev/copyright'
    if not copyright_file.is_file():
        raise ValueError(f'No installed musl-dev copyright file: {copyright_file}')
    text = copyright_file.read_text(encoding='utf-8')
    rendered.append('\nComponent: musl C library (Ubuntu package musl-dev)\n' + '-' * 72 + '\n'
                    + text + ('' if text.endswith('\n') else '\n'))
    return ''.join(rendered)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    command = commands.add_parser('fetch')
    command.add_argument('--dest', type=Path, required=True)
    command = commands.add_parser('appimagetool')
    command.add_argument('--arch', required=True)
    command.add_argument('--dest', type=Path, required=True)
    command = commands.add_parser('evidence')
    for name in ('runtime', 'sources', 'link_trace', 'link_map', 'build_record', 'prefix', 'runtime_object', 'output'):
        command.add_argument('--' + name.replace('_', '-'), type=Path, required=True)
    command.add_argument('--build-dir', type=Path)
    command.add_argument('--runtime-path', required=True, help='Path of the runtime file inside the AppDir')
    command.add_argument('--arch', required=True)
    command = commands.add_parser('notice')
    command.add_argument('--sources', type=Path, required=True)
    command.add_argument('--output', type=Path, required=True)
    command.add_argument('--host-root', type=Path, default=Path('/'),
                         help='Root of the Ubuntu system whose musl-dev copyright file is rendered')
    args = parser.parse_args()
    try:
        data = pins()
        if args.command == 'fetch':
            for name, path in fetch(data, args.dest).items():
                print(f'{name}\t{path}')
        elif args.command == 'appimagetool':
            print(appimagetool(data, args.arch, args.dest))
        elif args.command == 'evidence':
            evidence(data, args.runtime, args.runtime_path, args.sources, args.link_trace, args.link_map,
                     args.build_record, args.prefix, args.runtime_object, args.output, args.arch,
                     build_dir=args.build_dir)
            print(args.output / 'bundled-evidence.json')
        else:
            fetch(data, args.sources)
            args.output.write_text(notice(data, args.sources, args.host_root), encoding='utf-8', newline='\n')
    except (OSError, ValueError, KeyError, tarfile.TarError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'AppImage runtime evidence: {error}\n')


if __name__ == '__main__':
    sys.exit(main())
