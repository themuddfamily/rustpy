"""The AppImage runtime: pinned inputs, link attribution, evidence and its packaging wiring."""
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import re
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, ROOT / path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


RUNTIME = load('appimage_runtime_evidence', 'scripts/prepare-appimage-runtime-evidence.py')
LINUX = load('linux_native_evidence', 'scripts/prepare-linux-native-evidence.py')
COLLECT = load('collect_native_licenses', 'scripts/collect-native-licenses.py')
STAGE = load('stage_native_licenses', 'packaging/stage-native-licenses.py')


def archive(path, top, files):
    with tarfile.open(path, 'w:gz') as output:
        for name, text in files.items():
            data = text.encode()
            info = tarfile.TarInfo(top + '/' + name)
            info.size = len(data)
            output.addfile(info, io.BytesIO(data))
    return hashlib.sha256(path.read_bytes()).hexdigest()


class AppImageRuntimeEvidenceTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix='appimage-runtime-')
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name)

    def pins(self):
        """Two pinned sources in the shape of runtime-sources.json, with their archives."""
        sources = self.root / 'sources'
        sources.mkdir()
        runtime_sha = archive(sources / 'type2.tar.gz', 'type2-runtime-abc', {'LICENSE': 'Runtime MIT terms\n', 'src/runtime/runtime.c': 'int main;'})
        fuse_sha = archive(sources / 'fuse.tar.xz', 'fuse-3', {'LICENSE': 'Which files are LGPL\n', 'LGPL2.txt': 'LGPL text\n'})
        data = {'runtime_sources': [
            {'name': 'type2-runtime', 'title': 'AppImage type 2 runtime', 'version': '1', 'commit': 'a' * 40,
             'url': 'https://example.invalid/type2.tar.gz', 'file': 'type2.tar.gz', 'sha256': runtime_sha,
             'licenses': ['LICENSE'], 'libraries': []},
            {'name': 'libfuse', 'title': 'libfuse', 'version': '3', 'url': 'https://example.invalid/fuse.tar.xz',
             'file': 'fuse.tar.xz', 'sha256': fuse_sha, 'licenses': ['LICENSE', 'LGPL2.txt'], 'libraries': ['libfuse3.a']}],
            'appimagetool': {'version': '1.9.1', 'commit': 'b' * 40, 'assets': {}}}
        return data, sources

    def test_pins_name_fixed_releases_with_hashes_for_both_architectures(self):
        data = RUNTIME.pins()
        self.assertEqual(data['runtime_sources'][0]['name'], 'type2-runtime')
        for source in data['runtime_sources']:
            with self.subTest(source=source['name']):
                self.assertNotIn('continuous', source['url'])
                self.assertTrue(source['url'].startswith('https://'))
        self.assertIn(data['runtime_sources'][0]['commit'], data['runtime_sources'][0]['url'])
        self.assertEqual(set(data['appimagetool']['assets']), {'x86_64', 'aarch64'})
        for asset in data['appimagetool']['assets'].values():
            self.assertNotIn('continuous', asset['url'])
            self.assertIn('/' + data['appimagetool']['version'] + '/', asset['url'])
        # Every statically linked library maps to exactly one pinned source.
        libraries = [library for source in data['runtime_sources'] for library in source['libraries']]
        self.assertEqual(len(libraries), len(set(libraries)))
        self.assertEqual(set(libraries), {'libfuse3.a', 'libsquashfuse.a', 'libsquashfuse_ll.a', 'libzstd.a', 'libz.a', 'libmimalloc.a'})

    def test_trace_names_objects_and_archives_and_refuses_shared_libraries(self):
        trace = ('/usr/bin/ld: mode elf_x86_64\n/usr/lib/x86_64-linux-musl/rcrt1.o\n/build/runtime.o\n'
                 '/build/prefix/lib/libfuse3.a\n(/usr/lib/x86_64-linux-musl/libc.a)printf.o\n'
                 '/usr/lib/x86_64-linux-musl/libc.a(malloc.o)\n/build/src/data_sections.ld\n')
        self.assertEqual(RUNTIME.trace_inputs(trace), ['/usr/lib/x86_64-linux-musl/rcrt1.o', '/build/runtime.o',
                                                       '/build/prefix/lib/libfuse3.a', '/usr/lib/x86_64-linux-musl/libc.a'])
        with self.assertRaisesRegex(ValueError, 'fully static'):
            RUNTIME.trace_inputs('/usr/lib/x86_64-linux-gnu/libc.so.6\n')
        with self.assertRaisesRegex(ValueError, 'no inputs'):
            RUNTIME.trace_inputs('/usr/bin/ld: mode elf_x86_64\n')

    def test_every_linker_input_is_attributed_or_refused(self):
        data, _ = self.pins()
        prefix = self.root / 'prefix'
        copyright_file = self.root / 'copyright'
        copyright_file.write_text('musl terms')
        owners = {'/usr/lib/musl/libc.a': ('musl-dev', 'musl', '1.2.4-2', copyright_file),
                  '/usr/lib/gcc/crtbeginS.o': ('libgcc-13-dev', 'gcc-13', '13.3.0-6', copyright_file),
                  '/usr/lib/other/libssl.a': ('libssl-dev', 'openssl', '3.0', copyright_file)}
        owner = lambda path: owners[str(path)]
        runtime_object = self.root / 'runtime.o'
        inputs = [str(runtime_object), str(prefix / 'lib/libfuse3.a'), '/usr/lib/musl/libc.a', '/usr/lib/gcc/crtbeginS.o']
        pinned, ubuntu = RUNTIME.attribute(inputs, data, prefix, runtime_object, owner)
        self.assertEqual(pinned, {'type2-runtime': ['runtime.o'], 'libfuse': ['libfuse3.a']})
        self.assertEqual(sorted(ubuntu), [('gcc-13', '13.3.0-6'), ('musl', '1.2.4-2')])
        with self.assertRaisesRegex(ValueError, 'Unexpected library'):
            RUNTIME.attribute(inputs + [str(prefix / 'lib/libunknown.a')], data, prefix, runtime_object, owner)
        with self.assertRaisesRegex(ValueError, 'Unreviewed static input'):
            RUNTIME.attribute(inputs + ['/usr/lib/other/libssl.a'], data, prefix, runtime_object, owner)
        with self.assertRaisesRegex(ValueError, 'musl'):
            RUNTIME.attribute(inputs[:2], data, prefix, runtime_object, owner)
        with self.assertRaisesRegex(ValueError, 'runtime object'):
            RUNTIME.attribute(inputs[1:], data, prefix, runtime_object, owner)

    def test_runtime_evidence_merges_into_a_manifest_that_the_gate_accepts(self):
        data, sources = self.pins()
        build = self.root / 'build'
        prefix = build / 'prefix'
        (prefix / 'lib').mkdir(parents=True)
        appdir = self.root / 'AppDir'
        (appdir / 'usr/bin').mkdir(parents=True)
        (appdir / 'usr/lib/rustpy').mkdir(parents=True)
        binary = appdir / 'usr/bin/rustpy'
        binary.write_bytes(b'\x7fELF primary executable')
        runtime = appdir / 'usr/lib/rustpy/appimage-runtime'
        runtime.write_bytes(b'\x7fELF\x02\x01\x01\x00AI\x02' + bytes(64))
        musl_copyright = self.root / 'musl-copyright'
        musl_copyright.write_text('Format: dep5\nSource: https://musl.libc.org/releases/\n\nLicense: MIT\n')
        trace = build / 'link-trace.txt'
        trace.write_text(f'{build}/runtime.o\n{prefix}/lib/libfuse3.a\n/usr/lib/musl/libc.a\n')
        link_map = build / 'runtime.map'
        link_map.write_text(f'LOAD {build}/runtime.o\n')
        record = build / 'build-record.json'
        record.write_text('{}')
        owner = lambda path: ('musl-dev', 'musl', '1.2.4-2', musl_copyright)
        evidence = self.root / 'evidence'
        # A runtime without the AppImage magic bytes is not accepted as one.
        plain = self.root / 'plain'
        plain.write_bytes(b'\x7fELF' + bytes(64))
        with self.assertRaisesRegex(ValueError, 'magic'):
            RUNTIME.evidence(data, plain, 'usr/lib/rustpy/appimage-runtime', sources, trace, link_map, record,
                             prefix, build / 'runtime.o', self.root / 'unused', 'x86_64', owner)
        item = RUNTIME.evidence(data, runtime, 'usr/lib/rustpy/appimage-runtime', sources, trace, link_map, record,
                                prefix, build / 'runtime.o', evidence, 'x86_64', owner, build_dir=build)
        self.assertEqual(item['files'], {'usr/lib/rustpy/appimage-runtime': RUNTIME.digest(runtime)})
        self.assertEqual(item['ubuntu_sources'][0]['source'], 'musl')
        self.assertEqual(len(item['license_files']), 4)
        self.assertNotIn(str(build), (evidence / 'provenance/link-trace.txt').read_text())
        self.assertIn('a' * 40, (evidence / item['build_instructions']).read_text())
        self.assertIn('--appimage-extract', (evidence / item['replacement_instructions']).read_text())

        # The Linux producer merges it; an Ubuntu source package that the executable's own
        # evidence retains is referenced, not fetched again.
        output = self.root / 'manifest'
        output.mkdir()
        shared = output / 'sources/musl-1.2.4-2/musl_1.2.4.orig.tar.gz'
        shared.parent.mkdir(parents=True)
        shared.write_bytes(b'exact musl source')
        requested = []

        def ubuntu_archives(source, version):
            requested.append((source, version))
            return [shared]

        directory, loaded = LINUX.load_bundled_evidence(evidence, appdir.resolve())
        component = LINUX.merge_bundled_evidence(directory, loaded, output, 0, ubuntu_archives)
        self.assertEqual(requested, [('musl', '1.2.4-2')])
        self.assertIn('sources/musl-1.2.4-2/musl_1.2.4.orig.tar.gz', component['source_archives'])
        self.assertTrue(all(name.startswith('bundled/0/') for name in component['license_files']))
        static = {'name': 'musl', 'version': '1.2.4-2', 'license_files': [component['license_files'][-1]],
                  'source_archives': {'sources/musl-1.2.4-2/musl_1.2.4.orig.tar.gz': LINUX.digest(shared)},
                  'build_instructions': component['build_instructions'],
                  'replacement_instructions': component['replacement_instructions']}
        manifest = output / 'runtime-manifest.json'
        manifest.write_text(json.dumps({'binary_sha256': LINUX.digest(binary), 'system_static_components': [static],
                                        'components': [component]}))
        collected = self.root / 'collected'
        collected.mkdir()
        COLLECT.collect_runtime(manifest, appdir, collected, binary, 'packaged')
        retained = json.loads((collected / 'runtime-manifest.json').read_text())
        paths = [entry['path'] for record in retained['components'] + retained['system_static_components']
                 for entry in record.get('retained_evidence', [])]
        shared_copies = [path for path in paths if path.endswith('musl_1.2.4.orig.tar.gz')]
        # Both components reference the source; the bundle keeps one copy.
        self.assertEqual(len(shared_copies), 2)
        self.assertEqual(len(set(shared_copies)), 1)
        self.assertEqual(len([path for path in collected.rglob('*.orig.tar.gz')]), 1)
        # The licence gate checks each retained text of the runtime against the notices.
        texts = ['Runtime MIT terms', 'Which files are LGPL', 'LGPL text', musl_copyright.read_text()]
        self.assertEqual(STAGE.uncovered_notices(collected, '\n'.join(texts)), [])
        for index, text in enumerate(texts):
            with self.subTest(missing=text):
                missing = STAGE.uncovered_notices(collected, '\n'.join(texts[:index] + texts[index + 1:]))
                self.assertTrue(missing and all(entry.startswith('AppImage type 2 runtime') or entry.startswith('musl')
                                                for entry in missing), missing)

        # A changed runtime no longer matches its evidence.
        runtime.write_bytes(runtime.read_bytes() + b'changed')
        with self.assertRaisesRegex(ValueError, 'does not match'):
            LINUX.load_bundled_evidence(evidence, appdir.resolve())

    def test_covered_files_are_skipped_only_when_their_bytes_match(self):
        runtime = self.root / 'runtime'
        (runtime / 'usr/lib/rustpy').mkdir(parents=True)
        binary = runtime / 'rustpy'
        binary.write_bytes(b'\x7fELF binary')
        injected = runtime / 'usr/lib/rustpy/appimage-runtime'
        injected.write_bytes(b'\x7fELF runtime')
        with self.assertRaisesRegex(ValueError, 'own evidence'):
            LINUX.bundled_libraries(runtime, binary, self.root / 'host')
        covered = {'usr/lib/rustpy/appimage-runtime': LINUX.digest(injected)}
        self.assertEqual(LINUX.bundled_libraries(runtime, binary, self.root / 'host', covered=covered), {})
        with self.assertRaisesRegex(ValueError, 'differs from its supplied evidence'):
            LINUX.bundled_libraries(runtime, binary, self.root / 'host', covered={'usr/lib/rustpy/appimage-runtime': '0' * 64})

    def test_notice_carries_every_retained_licence_text(self):
        data, sources = self.pins()
        host = self.root / 'host'
        (host / 'usr/share/doc/musl-dev').mkdir(parents=True)
        (host / 'usr/share/doc/musl-dev/copyright').write_text('musl copyright text\n')
        rendered = RUNTIME.notice(data, sources, host)
        for text in ('Runtime MIT terms', 'Which files are LGPL', 'LGPL text', 'musl copyright text'):
            self.assertIn(text, rendered)
        notices = load('update_notices', 'packaging/update-notices.py')
        self.assertIn('packaging/NOTICE-appimage-runtime.txt', [path for _, path in notices.SOURCES])
        checked_in = (ROOT / 'packaging/NOTICE-appimage-runtime.txt').read_text()
        for source in RUNTIME.pins()['runtime_sources']:
            self.assertIn(f'Component: {source["title"]} {source["version"]} (', checked_in)

    def test_build_and_workflow_use_the_built_runtime_and_require_the_appimage(self):
        recipe = (ROOT / 'packaging/linux/build-appimage.sh').read_text()
        self.assertNotIn('continuous', recipe)
        self.assertIn('packaging/linux/appimage/build-runtime.sh', recipe)
        manifest = recipe.index('linux_native_manifest ')
        self.assertIn('"$RUNTIME_EVIDENCE"', recipe[manifest:recipe.index('\n', manifest)])
        self.assertLess(recipe.index('install -Dm755 "$RUNTIME_FILE"'), manifest)
        self.assertLess(manifest, recipe.index('stage-native-licenses.py'))
        self.assertLess(recipe.index('stage-native-licenses.py'), recipe.index('--runtime-file "$APPDIR/$RUNTIME_REL"'))
        build = (ROOT / 'packaging/linux/appimage/build-runtime.sh').read_text()
        self.assertIn('-Wl,--trace', build)
        self.assertIn('prepare-appimage-runtime-evidence.py" evidence', build)
        workflow = (ROOT / '.github/workflows/release.yml').read_text()
        linux = workflow.split('\n  linux:\n', 1)[1].split('\n  binary-lookup:\n', 1)[0]
        self.assertLess(linux.index('packaging/linux/appimage/build-runtime.sh'), linux.index('scripts/build-linux-release.sh'))
        step = linux.split('      - name: AppImage\n', 1)[1].split('      - name:', 1)[0]
        self.assertNotIn('if:', step)
        self.assertIn('build-appimage.sh --no-build', step)
        self.assertIn('target/appimage/*.AppImage target/linux-assets/', linux)
        self.assertIn('target/appimage/*-native-licenses.zip', linux)
        self.assertIn('RUSTPY_EXPECT_APPIMAGE=1', linux)
        acceptance = (ROOT / 'scripts/test-linux-packages.sh').read_text()
        self.assertIn('--appimage-extract-and-run', acceptance)
        self.assertIn('--appimage-extract >/dev/null', acceptance)
        self.assertIn('--appimage-offset', acceptance)
        self.assertNotRegex(acceptance, re.compile(r'^\s*"\$root/AppRun"\s*$', re.M))


if __name__ == '__main__':
    unittest.main()
