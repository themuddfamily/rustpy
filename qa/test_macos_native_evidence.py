"""Provenance and fail-closed controls for the macOS native evidence producer."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import struct
import tarfile
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location('macos_native_evidence', ROOT / 'scripts/prepare-macos-native-evidence.py')
EVIDENCE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(EVIDENCE)

CPU = {'arm64': 0x0100000c, 'x86_64': 0x01000007}


def command_string(kind, text, offset):
    data = text.encode() + b'\0'
    size = (offset + len(data) + 7) & ~7
    return struct.pack('<II', kind, size) + struct.pack('<I', offset) + b'\0' * (offset - 12) + data + b'\0' * (size - offset - len(data))


def macho(arch='arm64', code=b'\xc0\x03\x5f\xd6', filetype=2, install_id=None, dylibs=('/usr/lib/libSystem.B.dylib',),
          rpaths=('@executable_path/../Frameworks',), minos=(11, 0), signature=b''):
    """A minimal 64-bit Mach-O: one __TEXT,__text section, load commands, trailing 'signature' bytes."""
    commands = []
    if install_id:
        commands.append(command_string(EVIDENCE.LC_ID_DYLIB, install_id, 24))
    commands += [command_string(0xc, name, 24) for name in dylibs]
    commands += [command_string(EVIDENCE.LC_RPATH, name, 12) for name in rpaths]
    commands.append(struct.pack('<IIIIII', EVIDENCE.LC_BUILD_VERSION, 24, 1, (minos[0] << 16) | (minos[1] << 8), 0, 0))
    segment_size = 72 + 80
    commands_size = sum(len(item) for item in commands) + segment_size
    code_offset = 32 + commands_size
    section = struct.pack('<16s16sQQIIIIIIII', b'__text', b'__TEXT', 0x100000000 + code_offset, len(code), code_offset,
                          2, 0, 0, 0x80000400, 0, 0, 0)
    segment = struct.pack('<II16sQQQQIIII', EVIDENCE.LC_SEGMENT_64, segment_size, b'__TEXT', 0x100000000,
                          0x4000, 0, code_offset + len(code), 5, 5, 1, 0) + section
    header = struct.pack('<IIIIIIII', 0xfeedfacf, CPU[arch], 0, filetype, len(commands) + 1, commands_size, 0, 0)
    return header + segment + b''.join(commands) + code + signature


def fat(*slices):
    table = 8 + 20 * len(slices)
    offset = (table + 0xfff) & ~0xfff
    header = struct.pack('>II', 0xcafebabe, len(slices))
    body = b''
    for item in slices:
        arch = EVIDENCE.macho_info(item)['arch']
        header += struct.pack('>IIIII', CPU[arch], 0, offset + len(body), len(item), 12)
        body += item + b'\0' * (((len(item) + 0xfff) & ~0xfff) - len(item))
    return header + b'\0' * (offset - len(header)) + body


class MachOTests(unittest.TestCase):
    def test_load_commands_and_sections_are_read(self):
        info = EVIDENCE.macho_info(macho(install_id='@rpath/libssl.3.dylib', filetype=6,
                                         dylibs=('@rpath/libcrypto.3.dylib', '/usr/lib/libSystem.B.dylib'), rpaths=()))
        self.assertEqual(info['arch'], 'arm64')
        self.assertEqual(info['id'], '@rpath/libssl.3.dylib')
        self.assertEqual(info['dylibs'], ['@rpath/libcrypto.3.dylib', '/usr/lib/libSystem.B.dylib'])
        self.assertEqual(info['minos'], '11.0')
        self.assertEqual(info['sections'][0][:2], ['__TEXT', '__text'])
        self.assertEqual(info['sections'][0][-1], hashlib.sha256(b'\xc0\x03\x5f\xd6').hexdigest())
        with self.assertRaisesRegex(ValueError, '64-bit'):
            EVIDENCE.macho_info(b'\x7fELF' + b'\0' * 60)

    def test_universal_files_split_into_exact_slices(self):
        arm, intel = macho('arm64'), macho('x86_64', code=b'\xc3')
        slices = EVIDENCE.macho_slices(fat(arm, intel))
        self.assertEqual(slices, {'arm64': arm, 'x86_64': intel})
        self.assertEqual(EVIDENCE.macho_slices(arm), {'arm64': arm})
        broken = bytearray(fat(arm, intel))
        broken[8:12] = struct.pack('>I', CPU['x86_64'])  # the header names the wrong architecture
        with self.assertRaisesRegex(ValueError, 'does not match'):
            EVIDENCE.macho_slices(bytes(broken))
        with self.assertRaisesRegex(ValueError, 'Truncated'):
            EVIDENCE.macho_slices(fat(arm, intel)[:-4096])

    def test_signing_again_keeps_identity_but_code_changes_do_not(self):
        built = macho(filetype=6, install_id='@rpath/libodbc.2.dylib', rpaths=())
        signed = macho(filetype=6, install_id='@rpath/libodbc.2.dylib', rpaths=(), signature=b'Developer ID signature')
        self.assertNotEqual(built, signed)
        self.assertEqual(EVIDENCE.macho_info(built), EVIDENCE.macho_info(signed))
        patched = macho(filetype=6, install_id='@rpath/libodbc.2.dylib', rpaths=(), code=b'\x1f\x20\x03\xd5')
        self.assertNotEqual(EVIDENCE.macho_info(built), EVIDENCE.macho_info(patched))

    def test_only_system_and_bundled_libraries_may_be_loaded(self):
        bundled = {'libssl.3.dylib', 'libcrypto.3.dylib', 'libodbc.2.dylib'}
        EVIDENCE.check_dependencies(['/usr/lib/libSystem.B.dylib', '/System/Library/Frameworks/AppKit.framework/Versions/C/AppKit',
                                     '@rpath/libodbc.2.dylib'], bundled, 'rustpy')
        for dependency in ('/opt/homebrew/opt/openssl@3/lib/libssl.3.dylib', '/usr/local/lib/libodbc.2.dylib',
                           '@rpath/libgit2.1.9.dylib', '@loader_path/libssl.3.dylib'):
            with self.subTest(dependency=dependency), self.assertRaisesRegex(ValueError, 'neither'):
                EVIDENCE.check_dependencies([dependency], bundled, 'rustpy')

    def test_libraries_must_not_require_a_newer_macos(self):
        name = 'libodbc.2.dylib'
        EVIDENCE.check_library(EVIDENCE.macho_info(macho(filetype=6, install_id='@rpath/' + name, rpaths=())), name, {name}, '11.0')
        with self.assertRaisesRegex(ValueError, 'requires macOS 15.0'):
            EVIDENCE.check_library(EVIDENCE.macho_info(macho(filetype=6, install_id='@rpath/' + name, rpaths=(), minos=(15, 0))),
                                   name, {name}, '11.0')
        with self.assertRaisesRegex(ValueError, 'install name'):
            EVIDENCE.check_library(EVIDENCE.macho_info(macho(filetype=6, install_id='/opt/homebrew/lib/' + name, rpaths=())),
                                   name, {name}, '11.0')

    def test_used_libraries_follow_references_between_bundled_libraries(self):
        libraries = {'libssl.3.dylib': {'dylibs': ['@rpath/libcrypto.3.dylib', '/usr/lib/libSystem.B.dylib']},
                     'libcrypto.3.dylib': {'dylibs': ['/usr/lib/libSystem.B.dylib']},
                     'libodbc.2.dylib': {'dylibs': []}}
        self.assertEqual(EVIDENCE.used_libraries(['@rpath/libssl.3.dylib', '/usr/lib/libz.1.dylib'], libraries),
                         {'libssl.3.dylib', 'libcrypto.3.dylib'})


class LinkInventoryTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='macos-evidence-')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()

    def test_map_and_trace_name_every_loaded_file(self):
        text = ('# Path: /work/target/aarch64-apple-darwin/release/deps/rustpy-0123\n# Arch: arm64\n# Object files:\n'
                '[  0] linker synthesized\n'
                '[  1] /work/target/release/deps/rustpy-0123.rustpy.abc-cgu.0.rcgu.o\n'
                '[  2] /work/target/release/deps/libgit2_sys-0123.rlib(xdiff.o)\n'
                '[  3] /SDK/MacOSX.sdk/usr/lib/libSystem.tbd\n'
                '# Sections:\n# Address\tSize\tSegment\tSection\n0x100000000\t0x10\t__TEXT\t__text\n'
                '# Symbols:\n0x100000000\t0x10\t[  1] _main.o\n')
        self.assertEqual(EVIDENCE.map_inputs(text), {
            Path('/work/target/release/deps/rustpy-0123.rustpy.abc-cgu.0.rcgu.o'),
            Path('/work/target/release/deps/libgit2_sys-0123.rlib'), Path('/SDK/MacOSX.sdk/usr/lib/libSystem.tbd')})
        with self.assertRaisesRegex(ValueError, 'no object files'):
            EVIDENCE.map_inputs('# Object files:\n[  0] linker synthesized\n')
        trace = ('/work/native/lib/libssl.dylib\n/work/deps/libz_sys-1.rlib(adler32.o)\n'
                 'ld: warning: ignoring duplicate libraries\n/work/deps/rustpy-1.rcgu.o\n')
        self.assertEqual(EVIDENCE.trace_inputs(trace), {Path('/work/native/lib/libssl.dylib'),
                                                        Path('/work/deps/libz_sys-1.rlib'), Path('/work/deps/rustpy-1.rcgu.o')})

    def test_unknown_native_inputs_stop_the_producer(self):
        target, sysroot, sdk, native = (self.root / name for name in ('target', 'sysroot', 'sdk', 'target/macos-native/x'))
        (native / 'lib').mkdir(parents=True)
        (native / 'lib/libssl.3.dylib').write_bytes(b'library')
        (native / 'lib/libssl.dylib').symlink_to('libssl.3.dylib')
        paths = {sysroot / 'lib/rustlib/aarch64-apple-darwin/lib/libstd-1.rlib',
                 target / 'aarch64-apple-darwin/release/deps/rustpy-1.rustpy.a-cgu.0.rcgu.o',
                 native / 'lib/libssl.dylib', sdk / 'usr/lib/libSystem.tbd',
                 sdk / 'System/Library/Frameworks/AppKit.framework/AppKit.tbd'}
        found = EVIDENCE.classify(paths, target, sysroot, sdk, native, [])
        self.assertEqual(found['libraries'], {'libssl.3.dylib'})
        self.assertEqual(found['system'], {'/usr/lib/libSystem.tbd', '/System/Library/Frameworks/AppKit.framework/AppKit.tbd'})
        for unknown in (Path('/opt/homebrew/lib/libssl.dylib'), Path('/opt/homebrew/lib/libgit2.a'),
                        sysroot / 'lib/rustlib/aarch64-apple-darwin/lib/libclang_rt.osx.a', native / 'lib/libssl.a'):
            with self.subTest(unknown=unknown), self.assertRaises(ValueError):
                EVIDENCE.classify(paths | {unknown}, target, sysroot, sdk, native, [])
        with self.assertRaisesRegex(ValueError, 'RustPy objects'):
            EVIDENCE.classify({sysroot / 'lib/rustlib/x/lib/libstd-1.rlib'}, target, sysroot, sdk, native, [])

    def test_link_record_authenticates_the_linked_executable(self):
        linked, link_map, trace = self.root / 'rustpy', self.root / 'rustpy.map', self.root / 'link-trace.txt'
        linked.write_bytes(macho())
        link_map.write_text('# Object files:\n[  1] /work/rustpy.o\n')
        trace.write_text('/work/rustpy.o\n')
        record = {'linked_binary_sha256': EVIDENCE.digest(linked), 'link_map_sha256': EVIDENCE.digest(link_map),
                  'link_trace_sha256': EVIDENCE.digest(trace), 'rustc_commit': 'a' * 40}
        EVIDENCE.check_link_record(record, linked, link_map, trace, 'a' * 40)
        with self.assertRaisesRegex(ValueError, 'toolchain'):
            EVIDENCE.check_link_record(record, linked, link_map, trace, 'b' * 40)
        linked.write_bytes(macho(code=b'\x1f\x20\x03\xd5'))
        with self.assertRaisesRegex(ValueError, 'linked_binary_sha256'):
            EVIDENCE.check_link_record(record, linked, link_map, trace, 'a' * 40)


class CrateEvidenceTests(unittest.TestCase):
    def test_crates_published_without_licence_files_use_the_pinned_upstream_texts(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            home, output = root / 'cargo', root / 'out'
            name = 'objc2-exception-helper-0.1.1'
            data = b'objc2 crate'
            (home / 'registry/cache/index').mkdir(parents=True)
            with tarfile.open(home / 'registry/cache/index' / (name + '.crate'), 'w:gz') as archive:
                info = tarfile.TarInfo(name + '/src/try_catch.m')
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
            checksum = EVIDENCE.digest(home / 'registry/cache/index' / (name + '.crate'))
            repo = root / 'repo'
            (repo / 'texts').mkdir(parents=True)
            (repo / 'texts/LICENSE.md').write_text('objc2 terms')
            (repo / 'Cargo.lock').write_text('[[package]]\nname = "objc2-exception-helper"\nversion = "0.1.1"\n'
                                             f'checksum = "{checksum}"\n')
            overrides = root / 'overrides.json'
            entry = {'path': 'texts/LICENSE.md', 'url': 'https://example.invalid/LICENSE.md',
                     'sha256': EVIDENCE.digest(repo / 'texts/LICENSE.md')}
            overrides.write_text(json.dumps({'packages': {'objc2-exception-helper@0.1.1': {'files': [entry]}}}))
            output.mkdir()
            component = EVIDENCE.cargo_component({'name': 'objc2-exception-helper', 'version': '0.1.1'}, output, home, repo, overrides)
            self.assertEqual(component['license_files'], ['licenses/objc2-exception-helper-0.1.1/0-LICENSE.md'])
            self.assertEqual(list(component['source_archives']), ['sources/objc2-exception-helper-0.1.1.crate'])
            (repo / 'texts/LICENSE.md').write_text('altered terms')
            with self.assertRaisesRegex(ValueError, 'differs'):
                EVIDENCE.cargo_component({'name': 'objc2-exception-helper', 'version': '0.1.1'}, root / 'other', home, repo, overrides)
        self.assertIn('objc2-exception-helper', EVIDENCE.AUDITED_NATIVE)

    def test_provenance_keeps_non_utf8_maps_without_producer_paths(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            link_map, trace = root / 'rustpy.map', root / 'trace.txt'
            link_map.write_bytes(b'# Object files:\n[  1] ' + str(root / 'target/x.o').encode() + b'\n_sym\xc0\n')
            trace.write_text(str(root / 'target/x.o') + '\n')
            path = EVIDENCE.provenance_archive(root / 'p.tar.gz', link_map, trace, {'a': 1}, root / 'repo', root / 'target', root / 'sysroot')
            with tarfile.open(path) as archive:
                text = archive.extractfile('link.map').read()
            self.assertIn(b'$CARGO_TARGET_DIR/x.o', text)
            self.assertIn(b'\xc0', text)
            self.assertNotIn(str(root / 'target').encode(), text)


class ManifestTests(unittest.TestCase):
    """The packaged universal app is bound to each architecture's link and library build."""

    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='macos-manifest-')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name).resolve()
        self.pins = EVIDENCE.pins()
        self.names = sorted(EVIDENCE.bundled_names(self.pins))
        self.executables = {}
        self.libraries = {}
        for target, arch in EVIDENCE.TARGETS.items():
            proof = self.root / 'evidence' / target
            (proof / 'native').mkdir(parents=True)
            code = b'\xc3' if arch == 'x86_64' else b'\xc0\x03\x5f\xd6'
            executable = macho(arch, code=code, dylibs=('/usr/lib/libSystem.B.dylib', *('@rpath/' + name for name in self.names)))
            self.executables[arch] = executable
            (proof / 'rustpy').write_bytes(executable)
            (proof / 'rustpy.map').write_text('# Object files:\n[  1] /work/rustpy.o\n')
            (proof / 'link-trace.txt').write_text('/work/rustpy.o\n')
            files = {}
            for name in self.names:
                library = macho(arch, code=code + name.encode(), filetype=6, install_id='@rpath/' + name, rpaths=())
                self.libraries[(arch, name)] = library
                (proof / 'native' / name).write_bytes(library)
                files['lib/' + name] = hashlib.sha256(library).hexdigest()
            built = {'target': target, 'recipe_sha256': EVIDENCE.recipe_digest(), 'files': files,
                     'libraries': [{key: item[key] for key in ('name', 'version', 'url', 'sha256', 'dylibs')}
                                   for item in self.pins['libraries']],
                     'configure': [f'{item["name"]}: ./configure' for item in self.pins['libraries']]}
            (proof / 'native/build-record.json').write_text(json.dumps(built))
            record = {'linked_binary_sha256': hashlib.sha256(executable).hexdigest(), 'rustc_commit': 'a' * 40,
                      'link_map_sha256': EVIDENCE.digest(proof / 'rustpy.map'),
                      'link_trace_sha256': EVIDENCE.digest(proof / 'link-trace.txt')}
            (proof / 'link-record.json').write_text(json.dumps(record))
            (proof / 'link-provenance.tar.gz').write_bytes(b'provenance ' + target.encode())
            inventory = {'target': target, 'arch': arch, 'linked_binary_sha256': record['linked_binary_sha256'],
                         'rustc': {'release': '1.0.0', 'commit': 'a' * 40}, 'native_crates': [['libgit2-sys', '1.0']],
                         'apple_system_libraries': ['/usr/lib/libSystem.tbd']}
            (proof / 'inventory.json').write_text(json.dumps(inventory))
        self.app = self.root / 'RustPy.app'
        (self.app / 'Contents/MacOS').mkdir(parents=True)
        (self.app / 'Contents/Frameworks').mkdir()
        self.package()

    def package(self, executable=None, library=None):
        (self.app / 'Contents/MacOS/rustpy').write_bytes(executable or fat(self.executables['arm64'], self.executables['x86_64']))
        for name in self.names:
            (self.app / 'Contents/Frameworks' / name).write_bytes(
                (library or {}).get(name) or fat(self.libraries[('arm64', name)], self.libraries[('x86_64', name)]))

    def source(self, library, directory, downloads, cache=None):
        path = Path(directory) / EVIDENCE.source_name(library)
        path.parent.mkdir(parents=True, exist_ok=True)
        with tarfile.open(path, 'w:gz') as archive:
            for name in library['license_files']:
                data = f'{library["name"]} terms in {name}'.encode()
                info = tarfile.TarInfo(library['directory'] + '/' + name)
                info.size = len(data)
                archive.addfile(info, io.BytesIO(data))
        return path

    def build(self, output='out'):
        def rust(output, sysroot, release, commit, downloads):
            return {'name': 'Rust standard library and compiler builtins', 'version': release + '-' + commit,
                    'source_archives': {}}
        with patch.object(EVIDENCE.LINUX, 'rust_component', side_effect=rust), \
             patch.object(EVIDENCE, 'fetch_source', side_effect=self.source):
            return EVIDENCE.manifest(self.app / 'Contents/MacOS/rustpy', self.app,
                                     sorted((self.root / 'evidence').iterdir()), self.root / output, downloads=object())

    def test_universal_app_binds_both_architectures_and_bundled_libraries(self):
        manifest = json.loads(self.build().read_text())
        self.assertEqual(manifest['binary_sha256'], EVIDENCE.digest(self.app / 'Contents/MacOS/rustpy'))
        self.assertEqual(manifest['binary_stage'], 'pre-sign')
        self.assertEqual(set(manifest['link_records']), set(EVIDENCE.TARGETS))
        self.assertEqual(manifest['authenticated_native_crates_retained_by_collector'], ['libgit2-sys'])
        rust = manifest['system_static_components'][0]
        self.assertEqual(sorted(rust['source_archives']),
                         ['sources/link-provenance-aarch64-apple-darwin.tar.gz', 'sources/link-provenance-x86_64-apple-darwin.tar.gz'])
        covered = {path: sha for component in manifest['components'] for path, sha in component['files'].items()}
        self.assertEqual(covered, {f'Contents/Frameworks/{name}': EVIDENCE.digest(self.app / 'Contents/Frameworks' / name)
                                   for name in self.names})
        for component in manifest['components']:
            self.assertTrue(component['license_files'] and component['source_archives'] and component['provenance_files'])
            self.assertIn('install_name_tool -id @rpath/', (self.root / 'out' / component['replacement_instructions']).read_text())
        self.assertIn('arm64: unixODBC: ./configure', (self.root / 'out' / manifest['components'][1]['build_instructions']).read_text())

    def test_a_changed_executable_or_library_is_refused(self):
        changed = macho('x86_64', code=b'\x90', dylibs=('/usr/lib/libSystem.B.dylib', *('@rpath/' + n for n in self.names)))
        self.package(executable=fat(self.executables['arm64'], changed))
        with self.assertRaisesRegex(ValueError, 'x86_64 executable differs'):
            self.build('one')
        self.package(executable=self.executables['arm64'])
        with self.assertRaisesRegex(ValueError, 'link evidence'):
            self.build('two')
        name = self.names[0]
        other = macho('x86_64', code=b'\x90', filetype=6, install_id='@rpath/' + name, rpaths=())
        self.package(library={name: fat(self.libraries[('arm64', name)], other)})
        with self.assertRaisesRegex(ValueError, 'not the library built'):
            self.build('three')
        self.package()
        (self.app / 'Contents/Frameworks/libgit2.1.9.dylib').write_bytes(self.libraries[('arm64', name)])
        with self.assertRaisesRegex(ValueError, 'exactly'):
            self.build('four')

    def test_evidence_must_match_the_pinned_libraries_and_recipe(self):
        proof = self.root / 'evidence/x86_64-apple-darwin'
        built = json.loads((proof / 'native/build-record.json').read_text())
        built['libraries'][0]['version'] = '0.0.1'
        (proof / 'native/build-record.json').write_text(json.dumps(built))
        with self.assertRaisesRegex(ValueError, 'differ from the pinned'):
            self.build()
        built['libraries'][0]['version'] = self.pins['libraries'][0]['version']
        built['recipe_sha256'] = '0' * 64
        (proof / 'native/build-record.json').write_text(json.dumps(built))
        with self.assertRaisesRegex(ValueError, 'different recipe'):
            self.build('again')


class PinnedSourcesTests(unittest.TestCase):
    def test_pins_are_reviewed_and_the_notice_names_them(self):
        data = EVIDENCE.pins()
        self.assertEqual(data['deployment_target'], '11.0')
        self.assertEqual(EVIDENCE.bundled_names(data), {'libcrypto.3.dylib', 'libssl.3.dylib', 'libodbc.2.dylib'})
        notice = (ROOT / 'packaging/NOTICE-macos-bundled-libraries.txt').read_text(encoding='utf-8')
        for library in data['libraries']:
            self.assertIn(f'Library: {library["name"]} {library["version"]} - {library["url"]}\n', notice)
            for name in library['license_files']:
                self.assertIn(f'{library["directory"]}/{name}', notice)
        self.assertIn('packaging/NOTICE-macos-bundled-libraries.txt', (ROOT / 'packaging/update-notices.py').read_text())
        broken = dict(data, libraries=[dict(data['libraries'][0], url='http://example.invalid/openssl.tar.gz')])
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'pins.json'
            path.write_text(json.dumps(broken))
            with self.assertRaisesRegex(ValueError, 'Invalid pinned'):
                EVIDENCE.pins(path)

    def test_licence_texts_come_from_the_pinned_archive(self):
        library = EVIDENCE.pins()['libraries'][1]
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / 'source.tar.gz'
            with tarfile.open(path, 'w:gz') as archive:
                for name in library['license_files'][:1]:
                    info = tarfile.TarInfo(library['directory'] + '/' + name)
                    info.size = 5
                    archive.addfile(info, io.BytesIO(b'terms'))
            with self.assertRaisesRegex(ValueError, 'has no'):
                EVIDENCE.license_texts(path, library)

    def test_build_recipes_link_through_the_recorder_and_bundle_the_libraries(self):
        build = (ROOT / 'scripts/build-macos-release.sh').read_text()
        for text in ('scripts/record-native-link.py', '-Wl,-map,', '-Wl,-t', "'link-arg=-Wl,-rpath,@executable_path/../Frameworks'",
                     'packaging/macos/build-native-libraries.sh', 'prepare-macos-native-evidence.py inventory',
                     'PKG_CONFIG=/usr/bin/false', 'CARGO_PROFILE_RELEASE_STRIP=none'):
            self.assertIn(text, build)
        app = (ROOT / 'packaging/macos/build-app.sh').read_text()
        manifest = app.index('prepare-macos-native-evidence.py manifest')
        self.assertLess(app.index('lipo -create -output "$APP/Contents/Frameworks/$name"'), manifest)
        self.assertLess(manifest, app.index('stage-native-licenses.py --binary-stage pre-sign'))
        self.assertLess(app.index('stage-native-licenses.py'), app.index('codesign --force --sign - "$APP"'))
        self.assertNotIn('cargo build', app)
        native = (ROOT / 'packaging/macos/build-native-libraries.sh').read_text()
        self.assertIn('--with-included-ltdl', native)
        self.assertIn('install_name_tool -id "@rpath/$name"', native)
        self.assertIn('MACOSX_DEPLOYMENT_TARGET', native)


if __name__ == '__main__':
    unittest.main()
