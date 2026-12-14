"""Release packaging must carry project terms and source obligations together."""
import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import zipfile

ROOT = Path(__file__).resolve().parent.parent
SPEC = importlib.util.spec_from_file_location('stage_native_licenses', ROOT / 'packaging/stage-native-licenses.py')
STAGE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(STAGE)


class LicensePackagingTests(unittest.TestCase):
    def test_source_archive_and_native_evidence_travel_together(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / 'rustpy.exe'
            executable.write_bytes(b'fixture')
            output = root / 'Native-Licenses.zip'
            calls = []

            def collect(command, **kwargs):
                calls.append(command)
                if '--output' in command:
                    destination = Path(command[command.index('--output') + 1])
                    destination.mkdir()
                    (destination / 'native-license.txt').write_text('retained terms')
                    (destination / 'runtime-manifest.json').write_text('{"components": []}')
                    runtime = Path(command[command.index('--runtime-root') + 1])
                    self.assertEqual((runtime / 'rustpy.exe').read_bytes(), b'fixture')
                    binary = Path(command[command.index('--binary') + 1])
                    self.assertEqual(binary.read_bytes(), b'fixture')
                else:
                    Path(command[command.index('--source-bundle') + 1]).write_bytes(b'exact sources')

            notices = root / 'THIRD-PARTY-NOTICES.txt'
            notices.write_text('shipped notices')
            with patch.object(sys, 'argv', ['stage', '--runtime-file', str(executable), '--output', str(output)]), patch.object(STAGE.subprocess, 'run', side_effect=collect), patch.object(STAGE, 'NOTICES', notices), patch.dict(STAGE.os.environ, {'TMPDIR': str(root)}, clear=True):
                STAGE.main()
            self.assertEqual(len(calls), 2)
            with zipfile.ZipFile(output) as archive:
                self.assertEqual(archive.read('Native-Licenses/native-license.txt'), b'retained terms')
                self.assertEqual(archive.read('Native-Licenses/cargo-covered-sources.tar.gz'), b'exact sources')
                # Already-compressed source archives are stored, text is deflated.
                self.assertEqual(archive.getinfo('Native-Licenses/cargo-covered-sources.tar.gz').compress_type, zipfile.ZIP_STORED)
                self.assertEqual(archive.getinfo('Native-Licenses/native-license.txt').compress_type, zipfile.ZIP_DEFLATED)

    def test_shared_bundle_must_describe_the_packaged_executable(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            executable = root / 'rustpy.exe'
            executable.write_bytes(b'fixture')
            bundle = root / 'Native-Licenses.zip'

            def write(manifest, complete=True, revision='a' * 40, target='x86_64-pc-windows-msvc'):
                record = {'link': {'binary_sha256': STAGE.hashlib.sha256(b'fixture').hexdigest()},
                          'toolchain': {'source_revision': revision, 'target': target}}
                with zipfile.ZipFile(bundle, 'w') as archive:
                    archive.writestr('Native-Licenses/runtime-manifest.json', manifest)
                    archive.writestr('Native-Licenses/cargo-covered-sources.tar.gz', b'exact sources')
                    archive.writestr('Native-Licenses/static/0/4-build-record.json', STAGE.json.dumps(record))
                    if complete:
                        archive.writestr('Native-Licenses/COMPLETE', 'done')

            def check(*extra):
                with patch.object(sys, 'argv', ['stage', '--check-existing', str(bundle), '--binary', str(executable), *extra]):
                    STAGE.main()

            write('{"binary_sha256": "%s"}' % STAGE.hashlib.sha256(b'fixture').hexdigest())
            check()
            write('{"binary_sha256": "%s"}' % STAGE.hashlib.sha256(b'other build').hexdigest())
            with self.assertRaises(SystemExit):
                check()
            write('{"binary_sha256": "%s"}' % STAGE.hashlib.sha256(b'fixture').hexdigest(), complete=False)
            with self.assertRaises(SystemExit):
                check()
            # A binary restored from an earlier build must come from this revision and target.
            good = '{"binary_sha256": "%s"}' % STAGE.hashlib.sha256(b'fixture').hexdigest()
            write(good)
            check('--source-revision', 'a' * 40, '--target', 'x86_64-pc-windows-msvc')
            for arguments in (('--source-revision', 'b' * 40), ('--target', 'aarch64-pc-windows-msvc')):
                with self.subTest(arguments=arguments), self.assertRaises(SystemExit):
                    check(*arguments)

    def test_collection_failure_does_not_replace_reviewed_bundle(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            output = root / 'Native-Licenses.zip'
            output.write_bytes(b'existing reviewed bundle')
            with patch.object(sys, 'argv', ['stage', '--binary', str(output), '--runtime-root', str(root), '--output', str(output)]), patch.object(STAGE.subprocess, 'run', side_effect=subprocess.CalledProcessError(1, 'collector')), patch.dict(STAGE.os.environ, {'TMPDIR': str(root)}, clear=True):
                with self.assertRaises(subprocess.CalledProcessError):
                    STAGE.main()
            self.assertEqual(output.read_bytes(), b'existing reviewed bundle')

    def test_injected_runtime_requires_explicit_manifest_coverage(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / 'rustpy'
            binary.write_bytes(b'fixture')
            manifest = root / 'manifest.json'
            manifest.write_text('{"components": []}')
            arguments = ['stage', '--runtime-root', str(root), '--binary', str(binary),
                         '--required-native-file', 'usr/lib/rustpy/appimage-runtime',
                         '--output', str(root / 'Native-Licenses.zip')]
            with patch.object(sys, 'argv', arguments), patch.object(STAGE.subprocess, 'run') as collect, patch.dict(STAGE.os.environ, {'TMPDIR': str(root), 'RUSTPY_NATIVE_RUNTIME_MANIFEST': str(manifest)}, clear=True):
                with self.assertRaises(SystemExit):
                    STAGE.main()
                collect.assert_not_called()

    def test_appimage_injects_the_reviewed_retained_runtime(self):
        source = (ROOT / 'packaging/linux/build-appimage.sh').read_text()
        self.assertIn('--runtime-file "$APPDIR/$RUNTIME_REL"', source)
        self.assertIn('--required-native-file "$RUNTIME_REL"', source)
        self.assertLess(source.index('install -Dm755 "$RUNTIME_FILE" "$APPDIR/$RUNTIME_REL"'), source.index('stage-native-licenses.py'))
        macos = (ROOT / 'packaging/macos/build-app.sh').read_text()
        self.assertIn('--binary-stage pre-sign', macos)

    def test_native_package_hash_gate_runs_after_staging_strip(self):
        for recipe in ['packaging/linux/build-deb.sh', 'packaging/linux/build-rpm.sh']:
            source = (ROOT / recipe).read_text()
            with self.subTest(recipe=recipe):
                self.assertLess(source.index('"$STRIP_TOOL" --strip-'), source.index('stage-native-licenses.py --binary'))
                self.assertIn('--binary "$STAGE_BIN_DIR/rustpy"', source)
        deb = (ROOT / 'packaging/linux/build-deb.sh').read_text()
        self.assertIn('--locked --no-build --no-strip', deb)
        self.assertIn('CARGO_TARGET_DIR="$STAGE" cargo deb', deb)

    def test_linux_recipes_bind_the_manifest_to_the_staged_binary(self):
        for recipe, binary in [('packaging/linux/build-tar.sh', '"$stage/rustpy"'),
                               ('packaging/linux/build-deb.sh', '"$STAGE_BIN_DIR/rustpy"'),
                               ('packaging/linux/build-rpm.sh', '"$STAGE_BIN_DIR/rustpy"'),
                               ('packaging/linux/build-appimage.sh', '"$APPDIR/usr/bin/rustpy"'),
                               ('packaging/linux/snap/snapcraft.yaml', '"$CRAFT_PRIME/bin/rustpy"'),
                               ('packaging/linux/flatpak/build-flatpak.sh', '"$BUILD_DIR/files/bin/rustpy"')]:
            source = (ROOT / recipe).read_text()
            with self.subTest(recipe=recipe):
                manifest = source.index('linux_native_manifest ')
                self.assertIn(binary, source[manifest:source.index('\n', manifest)])
                # After the strip that fixes the packaged bytes, before the gate that reads the manifest.
                self.assertLess(source.index('--strip-'), manifest)
                self.assertLess(manifest, source.index('stage-native-licenses.py --binary'))
        helper = (ROOT / 'packaging/linux/native-evidence.sh').read_text()
        self.assertIn('[[ -z ${RUSTPY_NATIVE_RUNTIME_MANIFEST:-} ]] || return 0', helper)
        self.assertIn('scripts/prepare-linux-native-evidence.py', helper)
        # Release executables are linked through the recorder, in CI and inside snapcraft.
        build = (ROOT / 'scripts/build-linux-release.sh').read_text()
        self.assertIn('scripts/record-native-link.py', build)
        self.assertIn('-Wl,--trace', build)
        self.assertIn('scripts/build-linux-release.sh', (ROOT / 'packaging/linux/snap/snapcraft.yaml').read_text())
        workflow = (ROOT / '.github/workflows/release.yml').read_text()
        self.assertIn("run: scripts/build-linux-release.sh '${{ matrix.target }}'", workflow)
        self.assertNotIn('cargo build --locked --release -p rustpy --target ${{ matrix.target }}', workflow)

    def test_flatpak_ships_the_host_linked_executable_unchanged(self):
        recipe = (ROOT / 'packaging/linux/flatpak/build-flatpak.sh').read_text()
        manifest = (ROOT / 'packaging/linux/flatpak/dev.rustpy.RustPy.yml').read_text()
        # Linked on the Ubuntu host through the recorder, with a run path to the carried unixODBC.
        self.assertIn('RUNPATH="\\$ORIGIN/../lib/$MULTIARCH"', recipe)
        self.assertIn('RUSTPY_RELEASE_LINK_ARGS="-Wl,--disable-new-dtags,-rpath,$RUNPATH" scripts/build-linux-release.sh', recipe)
        self.assertIn('Library rpath: [$RUNPATH]', recipe)
        self.assertIn('cp -a -- "$LIBDIR/$library" "$APP/lib/$MULTIARCH/"', recipe)
        self.assertIn('LIBDIR="/usr/lib/$MULTIARCH"', recipe)
        # The manifest compiles nothing and keeps the staged bytes (no strip, no debuginfo split).
        self.assertNotIn('cargo', manifest)
        self.assertNotIn('rust-stable', manifest)
        self.assertIn("runtime-version: '49'", manifest)
        self.assertIn('      strip: false\n      no-debuginfo: true\n', manifest)
        self.assertIn('      - cp -a bin lib share /app/\n', manifest)
        self.assertIn('      - rustpy-app.json\n', manifest)
        self.assertIn('/packaging/linux/flatpak/rustpy-app.json', (ROOT / '.gitignore').read_text().splitlines())
        # The gate reads the tree flatpak-builder finished, before any bundle exists.
        self.assertLess(recipe.index('flatpak-builder "${ARGS[@]}"'), recipe.index('linux_native_manifest '))
        self.assertLess(recipe.index('cmp -s -- "$APP/bin/rustpy" "$BUILD_DIR/files/bin/rustpy"'), recipe.index('linux_native_manifest '))
        self.assertLess(recipe.index('stage-native-licenses.py --binary'), recipe.index('flatpak build-bundle'))
        self.assertIn('--runtime-root "$BUILD_DIR/files"', recipe)

    def test_installers_carry_notices_but_not_the_evidence_bundle(self):
        for recipe in ['packaging/windows/rustpy.iss', 'packaging/windows/rustpy.wxs', 'crates/rustpy/Cargo.toml',
                       'packaging/windows/build.ps1', 'packaging/linux/build-tar.sh']:
            source = (ROOT / recipe).read_text()
            with self.subTest(recipe=recipe):
                self.assertIn('THIRD-PARTY-NOTICES.txt', source)
                self.assertIn('LICENSE', source)
                self.assertNotIn('Native-Licenses.zip', source)
        # The notices tell every recipient where the corresponding source of a build is published.
        notices = (ROOT / 'THIRD-PARTY-NOTICES.txt').read_text(encoding='utf-8')
        self.assertIn('-native-licenses.zip', notices)
        self.assertIn('https://github.com/themuddfamily/rustpy/releases', notices)
        self.assertIn('rustpy-$Version-windows-$Arch-native-licenses.zip', (ROOT / 'packaging/windows/build.ps1').read_text())

    def test_staging_fails_when_the_notices_lack_a_retained_text(self):
        with tempfile.TemporaryDirectory() as directory:
            bundle = Path(directory) / 'Native-Licenses'
            component = bundle / 'static' / '0'
            component.mkdir(parents=True)
            (component / '0-zlib-native-notices.txt').write_text(
                'Locked Cargo package: libz-sys@1.0\r\nThese package texts do not replace separately retained vendor/native SDK terms.\r\n'
                '\r\nSource: libz-sys-1.0/LICENSE\r\nSHA256: ' + 'a' * 64 + '\r\n\r\nzlib terms  text\r\n'
                '\r\nSource: libz-sys-1.0/src/zlib/LICENSE\r\nSHA256: ' + 'b' * 64 + '\r\n\r\nnested zlib terms\r\n')
            (component / '1-vendor-terms.docx').write_bytes(b'PK')
            (bundle / 'NOTICE-native-runtime-dependencies.txt').write_text('native crate notice')
            records = [{'name': 'libz-sys', 'version': '1.0', 'license_files': ['zlib-native-notices.txt'],
                        'retained_evidence': [{'path': 'static\\0\\0-zlib-native-notices.txt'}]},
                       {'name': 'Microsoft Visual C++ CRT', 'version': '14', 'license_files': ['vendor-terms.docx'],
                        'evidence_kind': 'microsoft-redistributable',
                        'retained_evidence': [{'path': 'static/0/1-vendor-terms.docx'}]}]
            (bundle / 'runtime-manifest.json').write_text(STAGE.json.dumps({'components': records}))
            complete = 'native crate notice\nzlib terms text\nnested   zlib terms\nMicrosoft Visual C++ CRT'
            self.assertEqual(STAGE.uncovered_notices(bundle, complete), [])
            missing = STAGE.uncovered_notices(bundle, 'native crate notice\nzlib terms text')
            self.assertEqual(len(missing), 2)
            self.assertIn('nested zlib terms', missing[0])
            self.assertIn('do not name this component', missing[1])
            self.assertIn('NOTICE-native-runtime-dependencies', STAGE.uncovered_notices(bundle, complete.replace('native crate', 'stale'))[0])

    def test_rust_runtime_texts_must_be_in_the_notices(self):
        import io
        import tarfile
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)

            def archive(path, members):
                with tarfile.open(path, 'w:xz') as tar:
                    for name, text in members.items():
                        data = text.encode()
                        info = tarfile.TarInfo(name)
                        info.size = len(data)
                        tar.addfile(info, io.BytesIO(data))

            prefix = 'rust-src-1.0.0/rust-src/lib/rustlib/src/rust/'
            bundle = root / 'Native-Licenses'
            (bundle / 'static' / '0').mkdir(parents=True)
            archive(bundle / 'static/0/0-rust-src-1.0.0.tar.xz', {prefix + 'library/vendor/gimli/LICENSE-MIT': 'gimli terms',
                                                                   prefix + 'library/core/src/lib.rs': 'not a licence'})
            (bundle / 'static/0/1-rust-terms-7-compiler-rt-LICENSE.TXT').write_text('compiler-rt terms')
            records = [{'name': 'Rust standard library and compiler runtimes', 'version': '1.0.0',
                        'source_archives': {'rust-src-1.0.0.tar.xz': 'x', 'rustc-1.0.0-src.tar.xz': 'y'},
                        'license_files': ['rust-terms-7-compiler-rt-LICENSE.TXT', 'rust-terms-8-LICENSE-unrelated-tool'],
                        'retained_evidence': [{'path': 'static/0/0-rust-src-1.0.0.tar.xz'},
                                              {'path': 'static/0/1-rust-terms-7-compiler-rt-LICENSE.TXT'}]}]
            (bundle / 'runtime-manifest.json').write_text(STAGE.json.dumps({'components': records}))
            self.assertEqual(STAGE.uncovered_notices(bundle, 'gimli terms compiler-rt terms'), [])
            self.assertEqual(len(STAGE.uncovered_notices(bundle, 'gimli terms')), 1)
            self.assertIn('library/vendor/gimli/LICENSE-MIT', STAGE.uncovered_notices(bundle, 'compiler-rt terms')[0])
            # The checked-in notice is rendered from the same archives.
            rustc = root / 'rustc-1.0.0-src.tar.xz'
            archive(rustc, {'rustc-1.0.0-src/src/llvm-project/compiler-rt/LICENSE.TXT': 'compiler-rt terms'})
            rendered = STAGE.rust_runtime_notice(bundle / 'static/0/0-rust-src-1.0.0.tar.xz', rustc)
            self.assertEqual(STAGE.uncovered_notices(bundle, rendered), [])
            self.assertIn('Files: library/vendor/gimli/LICENSE-MIT', rendered)


if __name__ == '__main__':
    unittest.main()
