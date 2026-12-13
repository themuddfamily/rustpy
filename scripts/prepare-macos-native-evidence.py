#!/usr/bin/env python3
"""Prepare binary-bound licence evidence for the macOS app (RustPy.app).

RustPy for macOS links the Rust standard library and the native code of a few locked crates
statically, Apple's system libraries dynamically (they are part of macOS and are not
shipped), and OpenSSL and unixODBC dynamically from libraries that the app carries in
Contents/Frameworks. Those libraries are built from the upstream sources pinned in
packaging/macos/native-libraries.json (packaging/macos/build-native-libraries.sh), one
architecture per native Mac, and joined into universal files with lipo.

Subcommands:
  fetch          download the pinned upstream sources (SHA256-verified)
  record-native  record the libraries that build-native-libraries.sh built, or --check them
  inventory      after the recorded link of one architecture (scripts/build-macos-release.sh):
                 authenticate the link record, attribute every linker input and runtime
                 dependency, and retain what the manifest needs in that evidence directory
  manifest       for the staged RustPy.app: bind each architecture of the (universal)
                 executable to its link evidence and each bundled library to the build of
                 its architecture, then write the runtime-manifest.json that
                 packaging/stage-native-licenses.py reads
  notice         render packaging/NOTICE-macos-bundled-libraries.txt from the pinned sources

The executable is packaged exactly as linked (each slice of the universal file is the
recorded link output, before code signing); the bundled libraries may be signed again,
so they are compared by their load commands and section contents. This is a producer
evidence inventory, not a licence-compatibility decision or a replacement for acceptance.
"""
import argparse
import gzip
import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import urllib.parse

ROOT = Path(__file__).resolve().parents[1]
PINS = ROOT / 'packaging/macos/native-libraries.json'
RECIPE = (ROOT / 'packaging/macos/build-native-libraries.sh', PINS)
TARGETS = {'aarch64-apple-darwin': 'arm64', 'x86_64-apple-darwin': 'x86_64'}
CPU_TYPES = {0x0100000c: 'arm64', 0x01000007: 'x86_64'}
RPATH = '@executable_path/../Frameworks'
SYSTEM_PREFIXES = ('/usr/lib/', '/System/Library/')
# LC_LOAD_DYLIB, LC_LOAD_WEAK_DYLIB, LC_REEXPORT_DYLIB, LC_LAZY_LOAD_DYLIB, LC_LOAD_UPWARD_DYLIB
LOAD_DYLIB = {0xc, 0x80000018, 0x8000001f, 0x20, 0x80000023}
LC_ID_DYLIB = 0xd
LC_RPATH = 0x8000001c
LC_BUILD_VERSION = 0x32
LC_VERSION_MIN_MACOSX = 0x24
LC_SEGMENT_64 = 0x19
MH_EXECUTE = 2
MH_DYLIB = 6
ZEROFILL = {0x1, 0xc, 0x12}  # S_ZEROFILL, S_GB_ZEROFILL, S_THREAD_LOCAL_ZEROFILL: no file bytes
SHA256 = re.compile(r'[0-9a-f]{64}')
OVERRIDES = ROOT / 'packaging/cargo-license-overrides.json'


def load_linux():
    """The Linux producer's source, Cargo and Rust helpers are platform-neutral: reuse them."""
    spec = importlib.util.spec_from_file_location('prepare_linux_native_evidence',
                                                  ROOT / 'scripts/prepare-linux-native-evidence.py')
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


LINUX = load_linux()
digest = LINUX.digest
command = LINUX.command
# Crates whose native code only macOS builds compile: objc2-exception-helper's Objective-C
# shim that catches exceptions (try_catch.m).
AUDITED_NATIVE = LINUX.AUDITED_NATIVE | {'objc2-exception-helper'}


# --- Mach-O -------------------------------------------------------------------------------

def version_text(value):
    return f'{value >> 16}.{(value >> 8) & 0xff}' + (f'.{value & 0xff}' if value & 0xff else '')


def version_tuple(text):
    if not re.fullmatch(r'[0-9]+(?:\.[0-9]+){1,2}', text or ''):
        raise ValueError(f'Invalid macOS version: {text}')
    return tuple(int(part) for part in (text.split('.') + ['0'])[:3])


def load_string(body, position, size):
    offset = struct.unpack_from('<I', body, position + 8)[0]
    if not 12 <= offset < size:
        raise ValueError('Invalid Mach-O load command string')
    return body[position + offset:position + size].split(b'\0', 1)[0].decode('utf-8')


def name16(raw):
    return raw.split(b'\0', 1)[0].decode('ascii')


def macho_info(body):
    """Architecture, file type, install names, run paths, minimum macOS and section digests."""
    if len(body) < 32 or body[:4] != b'\xcf\xfa\xed\xfe':
        raise ValueError('Expected a 64-bit little-endian Mach-O file')
    cpu, _, filetype, count, commands_size, _, _ = struct.unpack_from('<IIIIIII', body, 4)
    if cpu not in CPU_TYPES:
        raise ValueError(f'Unsupported Mach-O CPU type {cpu:#x}')
    end = 32 + commands_size
    if end > len(body):
        raise ValueError('Truncated Mach-O load commands')
    info = {'arch': CPU_TYPES[cpu], 'filetype': filetype, 'id': None, 'dylibs': [], 'rpaths': [],
            'minos': None, 'sections': []}
    position = 32
    for _ in range(count):
        if position + 8 > end:
            raise ValueError('Truncated Mach-O load command')
        kind, size = struct.unpack_from('<II', body, position)
        if size < 8 or position + size > end:
            raise ValueError('Invalid Mach-O load command size')
        if kind in LOAD_DYLIB:
            info['dylibs'].append(load_string(body, position, size))
        elif kind == LC_ID_DYLIB:
            info['id'] = load_string(body, position, size)
        elif kind == LC_RPATH:
            info['rpaths'].append(load_string(body, position, size))
        elif kind == LC_BUILD_VERSION:
            platform, minos = struct.unpack_from('<II', body, position + 8)
            if platform != 1:
                raise ValueError('Mach-O file is not built for macOS')
            info['minos'] = version_text(minos)
        elif kind == LC_VERSION_MIN_MACOSX:
            info['minos'] = version_text(struct.unpack_from('<I', body, position + 8)[0])
        elif kind == LC_SEGMENT_64:
            sections = struct.unpack_from('<I', body, position + 64)[0]
            if 72 + sections * 80 > size:
                raise ValueError('Truncated Mach-O segment')
            for index in range(sections):
                section, segment, address, length, offset, align, _, _, flags, _, _, _ = struct.unpack_from(
                    '<16s16sQQIIIIIIII', body, position + 72 + index * 80)
                checksum = None
                if flags & 0xff not in ZEROFILL:
                    if offset + length > len(body):
                        raise ValueError('Truncated Mach-O section')
                    checksum = hashlib.sha256(body[offset:offset + length]).hexdigest()
                info['sections'].append([name16(segment), name16(section), address, length, align, flags, checksum])
        position += size
    info['sections'].sort(key=lambda entry: entry[:4])
    return info


def macho_slices(data):
    """{architecture: bytes} of a thin or universal (fat) Mach-O file."""
    if data[:4] in (b'\xca\xfe\xba\xbe', b'\xca\xfe\xba\xbf'):
        entry = '>IIQQII' if data[3] == 0xbf else '>IIIII'
        if len(data) < 8:
            raise ValueError('Truncated universal Mach-O header')
        count = struct.unpack_from('>I', data, 4)[0]
        table = 8 + count * struct.calcsize(entry)
        if not 0 < count <= 16 or table > len(data):
            raise ValueError('Unsupported universal Mach-O header')
        slices = {}
        for index in range(count):
            fields = struct.unpack_from(entry, data, 8 + index * struct.calcsize(entry))
            cpu, offset, length = fields[0], fields[2], fields[3]
            if offset < table or offset + length > len(data):
                raise ValueError('Truncated universal Mach-O slice')
            body = data[offset:offset + length]
            arch = macho_info(body)['arch']
            if CPU_TYPES.get(cpu) != arch or arch in slices:
                raise ValueError('Universal Mach-O header does not match its slices')
            slices[arch] = body
        return slices
    return {macho_info(data)['arch']: data}


def check_dependencies(dylibs, bundled, label):
    for dependency in dylibs:
        if dependency.startswith(SYSTEM_PREFIXES):
            continue
        if dependency.startswith('@rpath/') and dependency[len('@rpath/'):] in bundled:
            continue
        raise ValueError(f'{label} depends on {dependency}, which is neither a macOS system library '
                         'nor a library that the app carries')


def check_minimum(info, deployment, label):
    if info['minos'] is None or version_tuple(info['minos']) > version_tuple(deployment):
        raise ValueError(f'{label} requires macOS {info["minos"]}, newer than the declared {deployment}')


def check_library(info, name, bundled, deployment):
    if info['filetype'] != MH_DYLIB or info['id'] != '@rpath/' + name:
        raise ValueError(f'{name} must be a dynamic library with the install name @rpath/{name}')
    check_dependencies(info['dylibs'], bundled - {name}, name)
    check_minimum(info, deployment, name)


def used_libraries(executable_dylibs, libraries):
    """Bundled libraries that the executable loads, directly or through another bundled one."""
    pending = [name[len('@rpath/'):] for name in executable_dylibs if name.startswith('@rpath/')]
    used = set()
    while pending:
        name = pending.pop()
        if name in used:
            continue
        used.add(name)
        pending += [dependency[len('@rpath/'):] for dependency in libraries.get(name, {}).get('dylibs', [])
                    if dependency.startswith('@rpath/')]
    return used


# --- pinned sources and their build ------------------------------------------------------

def pins(path=PINS):
    data = json.loads(Path(path).read_text())
    version_tuple(data.get('deployment_target'))
    names = set()
    for library in data['libraries']:
        if (not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9.+-]*', library['name']) or library['name'] in names
                or not re.fullmatch(r'[0-9][A-Za-z0-9.+-]*', library['version'])
                or urllib.parse.urlparse(library['url']).scheme != 'https'
                or not SHA256.fullmatch(library['sha256'])
                or not re.fullmatch(r'[A-Za-z0-9][A-Za-z0-9._+-]*', library['directory'])
                or not library['license_files'] or not library['dylibs']):
            raise ValueError(f'Invalid pinned native library: {library.get("name")}')
        for name in library['license_files']:
            if Path(name).is_absolute() or '..' in Path(name).parts or '\\' in name:
                raise ValueError(f'Unsafe licence path in {library["name"]}: {name}')
        for name in library['dylibs']:
            if not re.fullmatch(r'lib[A-Za-z0-9_+-]+(?:\.[0-9]+)*\.dylib', name):
                raise ValueError(f'Invalid library file name in {library["name"]}: {name}')
        names.add(library['name'])
    return data


def bundled_names(data):
    return {name for library in data['libraries'] for name in library['dylibs']}


def source_name(library):
    return Path(urllib.parse.urlparse(library['url']).path).name


def fetch_source(library, directory, downloads, cache=None):
    """The verified source archive in directory, copied from a verified cache when possible."""
    destination = Path(directory) / source_name(library)
    cached = Path(cache) / source_name(library) if cache else None
    if cached and cached.is_file() and not destination.exists() and digest(cached) == library['sha256']:
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(cached, destination)
    return downloads.file(library['url'], destination, library['sha256'])


def license_texts(archive, library):
    """[(file, bytes)] of the library's pinned licence files, read from its source archive."""
    wanted = {library['directory'] + '/' + name: name for name in library['license_files']}
    found = {}
    with tarfile.open(archive) as source:
        for member in source:
            name = member.name.removeprefix('./')
            if name in wanted and member.isfile():
                found[wanted[name]] = source.extractfile(member).read()
    missing = [name for name in library['license_files'] if name not in found]
    if missing:
        raise ValueError(f'{source_name(library)} has no {", ".join(missing)}')
    return [(name, found[name]) for name in library['license_files']]


def recipe_digest():
    checksum = hashlib.sha256()
    for path in RECIPE:
        checksum.update(path.name.encode() + b'\0' + path.read_bytes() + b'\0')
    return checksum.hexdigest()


def native_files(native, data, arch):
    """Validate the libraries built for one architecture; {lib/<file>: SHA256}."""
    expected = bundled_names(data)
    directory = Path(native) / 'lib'
    present = {path.name for path in directory.iterdir() if path.is_file() and not path.is_symlink()}
    if present != expected:
        raise ValueError(f'Built libraries differ from the pinned ones: {sorted(present ^ expected)}')
    files = {}
    for name in sorted(expected):
        path = directory / name
        slices = macho_slices(path.read_bytes())
        if list(slices) != [arch]:
            raise ValueError(f'{name} is not a thin {arch} library')
        check_library(macho_info(slices[arch]), name, expected, data['deployment_target'])
        files['lib/' + name] = digest(path)
    return files


def record_native(native, target, check=False, data=None):
    data = data or pins()
    native = Path(native)
    path = native / 'build-record.json'
    if check:
        record = json.loads(path.read_text())
        if record.get('recipe_sha256') != recipe_digest() or record.get('target') != target:
            raise ValueError('The native libraries were built by a different recipe or for another target')
        if record.get('files') != native_files(native, data, TARGETS[target]):
            raise ValueError('The native libraries differ from their build record')
        return record

    def tool(arguments):
        try:
            return command(arguments).splitlines()[0]
        except (OSError, subprocess.CalledProcessError, IndexError):
            return None

    record = {'target': target, 'arch': TARGETS[target], 'deployment_target': data['deployment_target'],
              'recipe_sha256': recipe_digest(),
              'libraries': [{key: library[key] for key in ('name', 'version', 'url', 'sha256', 'dylibs')}
                            for library in data['libraries']],
              'configure': (native / 'configure-commands.txt').read_text().splitlines(),
              'toolchain': {'clang': tool(['xcrun', 'clang', '--version']),
                            'sdk': tool(['xcrun', '--sdk', 'macosx', '--show-sdk-version']),
                            'macos': tool(['sw_vers', '-productVersion'])},
              'files': native_files(native, data, TARGETS[target])}
    path.write_text(json.dumps(record, indent=2) + '\n')
    return record


# --- link inventory (one architecture) ----------------------------------------------------

def map_inputs(text):
    """Files in the '# Object files:' table of an ld64/ld-prime map (archives without members)."""
    paths = set()
    collecting = False
    for line in text.splitlines():
        if line.startswith('#'):
            collecting = line.strip() == '# Object files:'
            continue
        if not collecting:
            continue
        match = re.fullmatch(r'\[\s*[0-9]+\]\s+(.+?)\s*', line)
        if not match:
            continue
        entry = match[1]
        if entry == 'linker synthesized':
            continue
        member = re.fullmatch(r'(.+?\.(?:a|rlib))\((.+)\)', entry)
        paths.add(Path(member[1] if member else entry))
    if not paths:
        raise ValueError('The link map lists no object files')
    return paths


def trace_inputs(text):
    """Files that the linker reported loading (-t), one absolute path per line."""
    paths = set()
    for line in text.splitlines():
        line = line.strip()
        if not line.startswith('/'):
            continue
        member = re.fullmatch(r'(.+?\.(?:a|rlib))\((.+)\)', line)
        path = member[1] if member else line
        if re.search(r'\.(?:o|a|rlib|dylib|tbd)$', path):
            paths.add(Path(path))
    return paths


def check_link_record(record, linked_binary, link_map, link_trace, rustc_commit):
    for key, path in (('linked_binary_sha256', linked_binary), ('link_map_sha256', link_map),
                      ('link_trace_sha256', link_trace)):
        expected = record.get(key)
        if not isinstance(expected, str) or not SHA256.fullmatch(expected) or digest(path) != expected:
            raise ValueError(f'Link provenance mismatch: {key}')
    if record.get('rustc_commit') != rustc_commit:
        raise ValueError('Link record does not match the selected Rust toolchain')


def classify(paths, target_dir, sysroot, sdk, native, packages, copies=None, audited=None):
    """Attribute every linker input; unknown native code stops the producer."""
    copies = copies or {}
    audited = AUDITED_NATIVE if audited is None else audited
    rust = project = False
    crates = {}
    system = set()
    libraries = set()
    for supplied in sorted(paths):
        path = supplied.resolve()
        if path.is_relative_to(native):
            if path.suffix != '.dylib':
                raise ValueError(f'Unexpected input from the native library build: {path.name}')
            libraries.add(path.name)
            continue
        if path.is_relative_to(sysroot):
            if path.suffix != '.rlib':
                raise ValueError(f'Unreviewed toolchain native input: {path.name}')
            rust = True
            continue
        if path.is_relative_to(target_dir):
            if supplied.suffix == '.rlib':
                # A temporary archive is the crate's own archive of the directory above,
                # rewritten for this link: attribute it by that name, inspect the copy.
                package = LINUX.crate_owner(path.parent.parent / path.name if path in copies else path, packages)
                project |= package['name'].startswith('rustpy') and package.get('source') is None
                if LINUX.native_archive(copies.get(path, path)):
                    if package['name'] not in audited:
                        raise ValueError(f'Unreviewed Cargo native component: {package["name"]}')
                    crates[(package['name'], package['version'])] = package
            elif supplied.name.endswith('.rcgu.o'):
                if not supplied.name.startswith(('rustpy.', 'rustpy-')):
                    raise ValueError(f'Unattributed standalone Rust object: {supplied.name}')
                project = True
            else:
                package = LINUX.native_build_owner(path, target_dir, packages)
                if package['name'] not in audited:
                    raise ValueError(f'Unreviewed Cargo native component: {package["name"]}')
                crates[(package['name'], package['version'])] = package
            continue
        if supplied.name == 'symbols.o' and supplied.parent.name.startswith('rustc'):
            rust = True
            continue
        if path.suffix == '.tbd' and path.is_relative_to(sdk):
            system.add('/' + path.relative_to(sdk).as_posix())
            continue
        other_sdk = re.search(r'/SDKs/MacOSX[0-9.]*\.sdk(/.+\.tbd)$', path.as_posix())
        if other_sdk:  # Apple's stubs of the system libraries, from another installed SDK
            system.add(other_sdk[1])
            continue
        if path.suffix in ('.tbd', '.dylib') and str(path).startswith(SYSTEM_PREFIXES):
            system.add(str(path))
            continue
        raise ValueError(f'Unattributed linker input: {supplied}')
    if not rust or not project:
        raise ValueError('Link evidence must identify both the Rust toolchain and RustPy objects')
    return {'crates': crates, 'system': system, 'libraries': libraries}


def provenance_archive(path, link_map, link_trace, record, repo, target, sysroot):
    """Retain the link map, trace and record without the producer's directory names.

    Like the Linux producer's, but on bytes: ld64's map is not necessarily UTF-8.
    """
    replacements = [(str(target), '$CARGO_TARGET_DIR'), (str(sysroot), '$RUST_SYSROOT'), (str(repo), '$WORKSPACE'),
                    (str(Path(os.environ.get('TMPDIR', '/tmp')).resolve()), '$TASK_TMP'), (str(Path.home()), '$USER_HOME')]
    replacements.sort(key=lambda pair: len(pair[0]), reverse=True)

    def clean(data):
        for old, new in replacements:
            data = data.replace(old.encode(), new.encode())
        return data
    files = {'link.map': clean(Path(link_map).read_bytes()), 'link.trace': clean(Path(link_trace).read_bytes()),
             'link-record.json': clean(json.dumps(record, indent=2).encode())}
    with Path(path).open('wb') as destination, gzip.GzipFile(fileobj=destination, mode='wb', mtime=0) as compressed:
        with tarfile.open(fileobj=compressed, mode='w') as archive:
            for name, data in sorted(files.items()):
                info = tarfile.TarInfo(name)
                info.size = len(data)
                info.mode = 0o644
                archive.addfile(info, io.BytesIO(data))
    return Path(path)


def cargo_component(package, output, cargo_home, repo=ROOT, overrides=OVERRIDES):
    """The Linux producer's crate component; for a crate published without its licence files,
    the upstream texts that the Cargo notices pin (packaging/cargo-license-overrides.json)."""
    try:
        return LINUX.cargo_component(package, output, cargo_home, repo)
    except ValueError as error:
        if 'contains no licence texts' not in str(error):
            raise
    ident = package['name'] + '-' + package['version']
    pinned = json.loads(Path(overrides).read_text())['packages'].get(package['name'] + '@' + package['version'])
    if not pinned or not pinned.get('files'):
        raise ValueError(f'Native crate {ident} has no licence texts in its archive or in the pinned overrides')
    licenses = []
    for index, entry in enumerate(pinned['files']):
        source = Path(repo) / entry['path']
        if digest(source) != entry['sha256']:
            raise ValueError(f'Pinned licence text differs from its SHA256: {entry["path"]}')
        path = output / 'licenses' / ident / f'{index}-{source.name}'
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, path)
        licenses.append(path)
    archive = output / 'sources' / (ident + '.crate')
    return LINUX.component(output, 'Cargo native code: ' + package['name'], package['version'], [archive], licenses,
                           'The complete checksum-verified .crate archive retains the package build.rs and native\n'
                           'sources. Its licence texts, which the published crate omits, are the upstream files\n'
                           f'pinned for it in packaging/cargo-license-overrides.json ({pinned["files"][0]["url"]}).\n'
                           'Extract the archive and rebuild RustPy with its committed Cargo.lock, the recorded\n'
                           'Rust/compiler toolchain and release flags.\n',
                           'Modify the retained crate sources, configure a local Cargo patch for this exact package,\n'
                           'and rebuild/relink RustPy. Preserve the package native build features and target ABI.\n')


def inventory(target, proof, native, target_dir, repo=ROOT):
    data = pins()
    arch = TARGETS[target]
    proof, native, target_dir = Path(proof).resolve(), Path(native).resolve(), Path(target_dir).resolve()
    rust = dict(line.split(': ', 1) for line in command(['rustc', '-vV']).splitlines() if ': ' in line)
    record = json.loads((proof / 'link-record.json').read_text())
    link_map, link_trace, linked = proof / 'rustpy.map', proof / 'link-trace.txt', proof / 'rustpy'
    check_link_record(record, linked, link_map, link_trace, rust['commit-hash'])
    built = record_native(native, target, check=True, data=data)
    slices = macho_slices(linked.read_bytes())
    if list(slices) != [arch]:
        raise ValueError(f'The linked executable is not a thin {arch} executable')
    executable = macho_info(slices[arch])
    bundled = bundled_names(data)
    libraries = {name: macho_info((native / 'lib' / name).read_bytes()) for name in bundled}
    if executable['filetype'] != MH_EXECUTE:
        raise ValueError('The linked file is not an executable')
    check_dependencies(executable['dylibs'], bundled, 'rustpy')
    if used_libraries(executable['dylibs'], libraries) != bundled:
        raise ValueError('The executable does not use every pinned library: '
                         + ', '.join(sorted(bundled - used_libraries(executable['dylibs'], libraries))))
    if executable['rpaths'] != [RPATH]:
        raise ValueError(f'The executable must have exactly the run path {RPATH}: {executable["rpaths"]}')
    check_minimum(executable, data['deployment_target'], 'rustpy')
    sysroot = Path(command(['rustc', '--print', 'sysroot'])).resolve()
    sdk = Path(command(['xcrun', '--sdk', 'macosx', '--show-sdk-path'])).resolve()
    # ld64's map lists symbol names that need not be UTF-8.
    paths = (map_inputs(link_map.read_text(encoding='utf-8', errors='replace'))
             | trace_inputs(link_trace.read_text(encoding='utf-8', errors='replace')))
    found = classify(paths, target_dir, sysroot, sdk, native, LINUX.cargo_packages(repo),
                     LINUX.retained_inputs(record, proof))
    if not found['libraries'] <= bundled:
        raise ValueError('The link used libraries that are not pinned: ' + ', '.join(sorted(found['libraries'] - bundled)))
    # What the manifest needs later, on a machine without this target directory or toolchain.
    retained = proof / 'native'
    shutil.rmtree(retained, ignore_errors=True)
    retained.mkdir()
    shutil.copyfile(native / 'build-record.json', retained / 'build-record.json')
    for name in sorted(bundled):
        shutil.copyfile(native / 'lib' / name, retained / name)
    copy = proof / 'rust-sysroot'
    shutil.rmtree(copy, ignore_errors=True)
    docs = sysroot / 'share/doc/rust'
    for path in [sysroot / 'lib/rustlib/multirust-channel-manifest.toml', docs / 'COPYRIGHT-library.html',
                 *sorted((docs / 'licenses').glob('*.txt'))]:
        destination = copy / path.relative_to(sysroot)
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(path, destination)
    provenance_archive(proof / 'link-provenance.tar.gz', link_map, link_trace, record,
                       Path(repo).resolve(), target_dir, sysroot)
    result = {'producer': 'prepare-macos-native-evidence.py', 'target': target, 'arch': arch,
              'linked_binary_sha256': record['linked_binary_sha256'],
              'rustc': {'release': rust['release'], 'commit': rust['commit-hash']},
              'native_build_recipe_sha256': built['recipe_sha256'],
              'native_crates': sorted([name, version] for name, version in found['crates']),
              'apple_system_libraries': sorted(found['system']),
              'bundled_libraries': sorted(bundled), 'runtime_dependencies': executable['dylibs'],
              'rpaths': executable['rpaths'], 'minimum_macos': executable['minos']}
    (proof / 'inventory.json').write_text(json.dumps(result, indent=2) + '\n')
    return result


# --- manifest for the packaged app --------------------------------------------------------

def load_evidence(directory, data):
    proof = Path(directory).resolve()
    found = json.loads((proof / 'inventory.json').read_text())
    record = json.loads((proof / 'link-record.json').read_text())
    check_link_record(record, proof / 'rustpy', proof / 'rustpy.map', proof / 'link-trace.txt', found['rustc']['commit'])
    if record['linked_binary_sha256'] != found['linked_binary_sha256'] or TARGETS.get(found['target']) != found['arch']:
        raise ValueError(f'Inconsistent link evidence in {proof.name}')
    built = json.loads((proof / 'native/build-record.json').read_text())
    if built.get('target') != found['target'] or built.get('recipe_sha256') != recipe_digest():
        raise ValueError(f'The native libraries of {found["target"]} were built by a different recipe')
    pinned = [{key: library[key] for key in ('name', 'version', 'url', 'sha256', 'dylibs')} for library in data['libraries']]
    if built.get('libraries') != pinned:
        raise ValueError(f'The native libraries of {found["target"]} differ from the pinned ones')
    for relative, checksum in built['files'].items():
        if digest(proof / 'native' / Path(relative).name) != checksum:
            raise ValueError(f'Retained native library differs from its build record: {relative}')
    return {'proof': proof, 'inventory': found, 'record': record, 'built': built}


def library_instructions(library, evidence, deployment):
    files = ', '.join(library['dylibs'])
    commands = ''.join(f'  {item["inventory"]["arch"]}: {line}\n' for item in evidence
                       for line in item['built']['configure'] if line.startswith(library['name'] + ':'))
    build = (f'The source archive is the unmodified upstream {library["name"]} {library["version"]} release\n'
             f'({library["url"]}). packaging/macos/build-native-libraries.sh in the RustPy source of\n'
             'this release builds it on a Mac of each architecture (arm64 on Apple silicon, x86_64 on\n'
             f'Intel) with MACOSX_DEPLOYMENT_TARGET={deployment}; the configure commands were:\n{commands}'
             f'It then sets the install name of {files} to @rpath/<file> with install_name_tool -id\n'
             '(and references between the libraries likewise) and signs them ad hoc;\n'
             'packaging/macos/build-app.sh joins the architectures with lipo -create into\n'
             'RustPy.app/Contents/Frameworks. The build records retained with this component list the\n'
             'exact commands, the toolchain and the SHA256 of every library built.\n')
    replace = (f'{files}: separate shared libraries inside RustPy.app/Contents/Frameworks, loaded through\n'
               f'the executable\'s run path ({RPATH}); RustPy needs no relinking. To use a modified\n'
               f'{library["name"]}, build it from the retained source as described in the build instructions\n'
               '(for arm64 and x86_64, or only for the architecture of your Mac), give each library its\n'
               'install name with install_name_tool -id @rpath/<file> <file>, combine architectures with\n'
               'lipo -create, copy the result over the file of the same name in Contents/Frameworks and\n'
               'sign the changed app again:\n'
               '  codesign --force --sign - RustPy.app/Contents/Frameworks/<file>\n'
               '  codesign --force --sign - RustPy.app\n')
    return build, replace


def manifest(binary, runtime_root, evidence_directories, output, repo=ROOT, sources_cache=None, downloads=None):
    data = pins()
    deployment = data['deployment_target']
    output, runtime, binary = Path(output).resolve(), Path(runtime_root).resolve(), Path(binary).resolve()
    if output.is_relative_to(runtime):
        raise ValueError('Evidence output must be outside the runtime staging root')
    if not binary.is_relative_to(runtime):
        raise ValueError('Final binary must be inside the runtime staging root')
    if output.exists() and any(output.iterdir()):
        raise ValueError('Evidence output directory must be empty')
    evidence = [load_evidence(directory, data) for directory in evidence_directories]
    by_arch = {item['inventory']['arch']: item for item in evidence}
    if not evidence or len(by_arch) != len(evidence):
        raise ValueError('Give the link evidence of each architecture once')
    commits = {item['inventory']['rustc']['commit'] for item in evidence}
    if len(commits) != 1:
        raise ValueError('The architectures were linked with different Rust toolchains')
    slices = macho_slices(binary.read_bytes())
    if set(slices) != set(by_arch):
        raise ValueError(f'The packaged executable has {sorted(slices)}, the link evidence {sorted(by_arch)}')
    bundled = bundled_names(data)
    for arch, body in slices.items():
        if hashlib.sha256(body).hexdigest() != by_arch[arch]['inventory']['linked_binary_sha256']:
            raise ValueError(f'The packaged {arch} executable differs from the recorded link output')
        info = macho_info(body)
        check_dependencies(info['dylibs'], bundled, f'rustpy ({arch})')
        if info['rpaths'] != [RPATH]:
            raise ValueError(f'The packaged {arch} executable lacks the run path {RPATH}')
    frameworks = runtime / 'Contents/Frameworks'
    present = {path.name for path in frameworks.iterdir()} if frameworks.is_dir() else set()
    if present != bundled:
        raise ValueError(f'Contents/Frameworks must hold exactly {sorted(bundled)}, not {sorted(present)}')
    for name in sorted(bundled):
        packaged = macho_slices((frameworks / name).read_bytes())
        if set(packaged) != set(by_arch):
            raise ValueError(f'Contents/Frameworks/{name} has {sorted(packaged)}, the executable {sorted(by_arch)}')
        for arch, body in packaged.items():
            built = macho_slices((by_arch[arch]['proof'] / 'native' / name).read_bytes())[arch]
            if macho_info(body) != macho_info(built):
                raise ValueError(f'Contents/Frameworks/{name} ({arch}) is not the library built for that architecture')
    output.mkdir(parents=True, exist_ok=True)
    downloads = downloads or LINUX.Downloads()
    ordered = [by_arch[arch] for arch in sorted(by_arch)]
    first = ordered[0]['inventory']
    rust = LINUX.rust_component(output, ordered[0]['proof'] / 'rust-sysroot', first['rustc']['release'],
                                first['rustc']['commit'], downloads)
    for item in ordered:
        archive = output / 'sources' / f'link-provenance-{item["inventory"]["target"]}.tar.gz'
        archive.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(item['proof'] / 'link-provenance.tar.gz', archive)
        rust['source_archives'][archive.relative_to(output).as_posix()] = digest(archive)
    static = [rust]
    crates = sorted({tuple(entry) for item in ordered for entry in item['inventory']['native_crates']})
    cargo_home = Path(os.environ.get('CARGO_HOME', Path.home() / '.cargo'))
    for name, version in crates:
        if name not in LINUX.RETAINED_NATIVE:
            static.append(cargo_component({'name': name, 'version': version}, output, cargo_home, Path(repo)))
    provenance = {}
    for item in ordered:
        path = output / 'provenance' / f'{item["inventory"]["target"]}-native-build-record.json'
        path.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(item['proof'] / 'native/build-record.json', path)
        provenance[path.relative_to(output).as_posix()] = digest(path)
    components = []
    for library in data['libraries']:
        archive = fetch_source(library, output / 'sources', downloads, sources_cache)
        licenses = []
        for index, (name, text) in enumerate(license_texts(archive, library)):
            path = output / 'licenses' / library['name'] / f'{index}-{Path(name).name}'
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(text)
            licenses.append(path)
        build, replace = library_instructions(library, ordered, deployment)
        entry = LINUX.component(output, library['name'], library['version'], [archive], licenses, build, replace)
        entry['files'] = {f'Contents/Frameworks/{name}': digest(frameworks / name) for name in library['dylibs']}
        entry['provenance_files'] = dict(provenance)
        components.append(entry)
    result = {'binary_sha256': digest(binary), 'binary_stage': 'pre-sign',
              'system_static_components': static, 'components': components,
              'producer': 'prepare-macos-native-evidence.py',
              'link_records': {item['inventory']['target']: item['record'] for item in ordered},
              'minimum_macos': deployment,
              'host_dynamic_dependencies_not_bundled': sorted({name for item in ordered
                                                               for name in item['inventory']['apple_system_libraries']}),
              'authenticated_native_crates_retained_by_collector': sorted(name for name, _ in crates
                                                                          if name in LINUX.RETAINED_NATIVE)}
    path = output / 'runtime-manifest.json'
    path.write_text(json.dumps(result, indent=2) + '\n')
    return path


# --- notice -------------------------------------------------------------------------------

def notice(sources, downloads=None, data=None):
    """Render packaging/NOTICE-macos-bundled-libraries.txt from the pinned source archives."""
    data = data or pins()
    downloads = downloads or LINUX.Downloads()
    files = [name for library in data['libraries'] for name in library['dylibs']]
    names = [library['name'] for library in data['libraries']]
    rendered = [f'{" and ".join(names)} shared libraries (macOS app)\n\n'
                'RustPy.app carries OpenSSL (which libssh2 uses for Git over SSH) and the unixODBC driver\n'
                'manager, with the GNU libltdl library that unixODBC includes, as separate shared libraries\n'
                f'in Contents/Frameworks: {", ".join(files)}.\n'
                'They are built from the unmodified upstream source releases listed below and can be\n'
                'replaced. Their licence files follow. The exact source archives, with build and\n'
                "replacement instructions, are part of the macOS build's native licence evidence,\n"
                'published next to the disk image (see the start of this file). Generated by\n'
                'scripts/prepare-macos-native-evidence.py notice; identical texts appear once.\n\n']
    texts = {}
    for library in data['libraries']:
        rendered.append(f'Library: {library["name"]} {library["version"]} - {library["url"]}\n')
        archive = fetch_source(library, sources, downloads)
        for name, text in license_texts(archive, library):
            texts.setdefault(text.decode('utf-8').replace('\r\n', '\n'), []).append(
                f'{library["directory"]}/{name}')
    for text, labels in texts.items():
        rendered.append('\nFiles: ' + ', '.join(labels) + '\n' + '-' * 72 + '\n'
                        + text + ('' if text.endswith('\n') else '\n'))
    return ''.join(rendered)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest='command', required=True)
    fetch = commands.add_parser('fetch', help='download the pinned sources; print name, directory, archive')
    fetch.add_argument('--output', type=Path, required=True)
    record = commands.add_parser('record-native', help='record or --check the built native libraries')
    record.add_argument('--native', type=Path, required=True)
    record.add_argument('--target', choices=sorted(TARGETS), required=True)
    record.add_argument('--check', action='store_true')
    found = commands.add_parser('inventory', help='attribute the recorded link of one architecture')
    found.add_argument('--target', choices=sorted(TARGETS), required=True)
    found.add_argument('--proof', type=Path, required=True, help='link evidence directory of build-macos-release.sh')
    found.add_argument('--native', type=Path, required=True, help='output of build-native-libraries.sh')
    found.add_argument('--target-dir', type=Path, default=Path(os.environ.get('CARGO_TARGET_DIR', ROOT / 'target')))
    found.add_argument('--repo', type=Path, default=ROOT)
    bound = commands.add_parser('manifest', help='write the runtime manifest of the staged app')
    bound.add_argument('--binary', type=Path, required=True)
    bound.add_argument('--runtime-root', type=Path, required=True)
    bound.add_argument('--evidence', type=Path, action='append', required=True, help='link evidence of one architecture')
    bound.add_argument('--output', type=Path, required=True)
    bound.add_argument('--sources', type=Path, help='directory of already downloaded pinned sources')
    bound.add_argument('--repo', type=Path, default=ROOT)
    text = commands.add_parser('notice', help='render the notice of the bundled libraries')
    text.add_argument('--sources', type=Path, required=True, help='download directory for the pinned sources')
    text.add_argument('--output', type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == 'fetch':
            downloads = LINUX.Downloads()
            for library in pins()['libraries']:
                archive = fetch_source(library, args.output, downloads)
                print(f'{library["name"]}\t{library["directory"]}\t{archive}')
        elif args.command == 'record-native':
            record_native(args.native, args.target, args.check)
        elif args.command == 'inventory':
            inventory(args.target, args.proof, args.native, args.target_dir, args.repo)
        elif args.command == 'manifest':
            print(manifest(args.binary, args.runtime_root, args.evidence, args.output, args.repo, args.sources))
        else:
            args.output.write_text(notice(args.sources), encoding='utf-8', newline='\n')
    except (OSError, ValueError, KeyError, IndexError, struct.error, tarfile.TarError,
            subprocess.CalledProcessError) as error:
        parser.exit(1, f'macOS native evidence: {error}\n')


if __name__ == '__main__':
    sys.exit(main())
