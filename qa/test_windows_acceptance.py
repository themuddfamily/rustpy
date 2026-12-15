"""Wiring of the Windows GUI and NVDA acceptance script, its .bat wrapper and its workflow.

The script itself runs only on Windows (a hosted runner or the owner's PC); these checks pin
what must not drift: Windows PowerShell 5.1 compatibility, the private portable NVDA, the
isolated RustPy configuration, the input script RustPy parses, and a dispatch-only workflow.
"""
from pathlib import Path
import re
import unittest

ROOT = Path(__file__).resolve().parent.parent
SCRIPT = ROOT / 'qa/windows/run-nvda-acceptance.ps1'
WRAPPER = ROOT / 'qa/windows/run-nvda-acceptance.bat'
WORKFLOW = ROOT / '.github/workflows/windows-acceptance.yml'

# Commands and egui key names understood by crates/rustpy-ui/src/input_script.rs.
INPUT_COMMANDS = {'wait', 'key', 'type', 'typefast', 'mark'}
KEY_NAMES = {'Escape', 'Enter', 'Space', 'Tab', 'F12', 'Home', 'End'} | {chr(c) for c in range(ord('A'), ord('Z') + 1)} | set('0123456789')
MODIFIERS = {'ctrl', 'shift', 'alt'}


class WindowsAcceptanceScriptTests(unittest.TestCase):
    def setUp(self):
        self.raw = SCRIPT.read_bytes()
        self.text = self.raw.decode('ascii')

    def test_script_is_plain_ascii_for_windows_powershell_5_1(self):
        # Windows PowerShell 5.1 reads a script without a byte order mark in the ANSI code page.
        self.assertTrue(all(b < 0x80 for b in self.raw))
        self.assertNotIn('#Requires -Version 7', self.text)
        self.assertNotIn('$IsWindows', self.text)
        self.assertNotIn('??', self.text)
        self.assertNotIn('-Parallel', self.text)
        self.assertIn('-UseBasicParsing', self.text)

    def test_nvda_is_pinned_portable_private_and_never_someone_elses(self):
        version = re.search(r"\$NvdaVersion = '(\d{4}\.\d+(?:\.\d+)?)'", self.text)
        digest = re.search(r"\$NvdaSha256 = '([0-9a-f]{64})'", self.text)
        self.assertIsNotNone(version)
        self.assertIsNotNone(digest)
        self.assertIn('nvda_$NvdaVersion.exe', self.text)
        self.assertIn('-ne $NvdaSha256', self.text)
        self.assertIn("'--create-portable-silent', \"--portable-path=", self.text)
        start = self.text[self.text.index('function Start-Nvda'):self.text.index('function Read-Shared')]
        for argument in ("'-c'", '--log-file=', "'-l', '12'", "'--no-sr-flag'", "'--disable-addons'"):
            self.assertIn(argument, start)
        self.assertIn('synth = silence', self.text.replace("$Synth = if ($Audible) { 'auto' } else { 'silence' }", 'synth = silence'))
        # An NVDA that already runs is detected before anything starts, and never stopped by name.
        main = self.text[self.text.index('$ExitCode = 0\n$NvdaExe = $null'):]
        self.assertLess(main.index('Test-NvdaRunning'), main.index('Resolve-RustPy'))
        self.assertLess(main.index('Test-NvdaRunning'), main.index('Prepare-Nvda'))
        self.assertNotRegex(self.text, r'(?i)taskkill|Stop-Process\s+-Name')
        stop = self.text[self.text.index('function Stop-Nvda'):self.text.index('# Keyboard route')]
        self.assertIn('StartsWith($NvdaDir', stop)

    def test_rustpy_runs_isolated_and_keys_only_reach_its_window(self):
        for variable in ('RUSTPY_CONFIG_DIR', 'RUSTPY_SYSTEM_DIR', 'RUSTPY_LOG_DIR', 'RUSTPY_TRUST_ALL'):
            self.assertIn(f"EnvironmentVariables['{variable}']", self.text)
        self.assertIn("-like 'RUSTPY_*'", self.text)
        route = self.text[self.text.index('function Stop-At'):self.text.index('function Seek-Focus')]
        self.assertLess(route.index('Ensure-Foreground'), route.index('::Chord('))
        self.assertLess(route.index('Ensure-Foreground', route.index('if ($Text)')), route.index('::Text('))

    def test_tour_is_a_valid_rustpy_input_script(self):
        block = re.search(r'\$Tour = @\((.*?)\n    \)', self.text, re.S)
        self.assertIsNotNone(block)
        lines = re.findall(r"'([^']*)'", block.group(1))
        self.assertGreater(len(lines), 20)
        marks = []
        for line in lines:
            words = line.split()
            self.assertIn(words[0], INPUT_COMMANDS, line)
            if words[0] == 'wait':
                float(words[1])
            elif words[0] == 'key':
                self.assertIn(words[1], KEY_NAMES, line)
                self.assertTrue(set(words[2:]) <= MODIFIERS, line)
            elif words[0] == 'mark':
                marks.append(words[1])
        expected = re.search(r"foreach \(\$M in @\(([^)]*)\)\)", self.text).group(1)
        self.assertEqual(re.findall(r"'([^']+)'", expected), marks)

    def test_exit_question_must_be_spoken_as_a_dialog_with_its_message(self):
        # NVDA once said only "Terminate and Exit button": the dialog's name, its role and the
        # question itself are required in the speech, and a dialog element in UI Automation.
        ask = self.text[self.text.index("$Ask = Stop-At -Label 'closing with a running terminal"):]
        ask = ask[:ask.index('\n')]
        expect = re.search(r'-Expect @\(([^)]*)\)', ask).group(1)
        patterns = re.findall(r"'([^']+)'", expect)
        for pattern in ('exit rustpy', 'dialog', 'still running.{0,80}terminate and exit'):
            self.assertIn(pattern, patterns)
        self.assertNotIn('exit rustpy|terminate', patterns)
        self.assertIn("$ExitDump = Dump-Uia 'b-exit-dialog'", self.text)
        self.assertIn("'the exit question is a dialog in UI Automation'", self.text)
        self.assertIn("\\[Window\\] 'Exit RustPy'", self.text)

    def test_menu_bar_roles_and_keyboard_entry_are_hard_checks(self):
        menu = self.text[self.text.index('    # Menu bar.'):self.text.index('    # Find Action.')]
        for name in ('the menu bar and the open File menu are exposed as menu bar / menu / menu items',
                     'File menu: Down moves into the open menu'):
            self.assertIn(f"Check 'B' ", menu[menu.index(name) - 80:menu.index(name)], name)
        self.assertNotIn("'warn'", menu)
        for role in (r'\[MenuBar\]', r'\[Menu\] ', r'\[MenuItem\] '):
            self.assertIn(role, menu)

    def test_result_bundle_and_exit_codes(self):
        for name in ('results.json', 'summary.txt', 'nvda.log', "uia-$Label.txt", 'screenshots'):
            self.assertIn(name, self.text)
        self.assertIn('CreateEntryFromFile($Archive', self.text)
        self.assertIn('$ExitCode = 3', self.text)
        self.assertTrue(self.text.rstrip().endswith('exit $ExitCode'))


class WindowsAcceptanceWrapperTests(unittest.TestCase):
    def test_wrapper_is_a_crlf_batch_file_that_passes_options_through(self):
        raw = WRAPPER.read_bytes()
        self.assertTrue(all(b < 0x80 for b in raw))
        self.assertEqual(raw.count(b'\n'), raw.count(b'\r\n'))
        text = raw.decode('ascii')
        self.assertIn('powershell.exe -NoProfile -ExecutionPolicy Bypass -File "%~dp0run-nvda-acceptance.ps1" %*', text)
        self.assertIn('if not defined CI pause', text)
        self.assertIn('exit /b %RESULT%', text)

    def test_run_started_from_powershell_7_does_not_depend_on_its_module_path(self):
        # Windows PowerShell started from PowerShell 7 inherits PSModulePath and then lacks
        # Get-FileHash and the other script functions of its own utility module.
        wrapper = WRAPPER.read_bytes().decode('ascii')
        self.assertLess(wrapper.index('set "PSModulePath="'), wrapper.index('powershell.exe'))
        script = SCRIPT.read_text(encoding='utf-8')
        for command in ('Get-FileHash', 'New-TemporaryFile', 'New-Guid', 'Format-Hex'):
            self.assertNotRegex(script, r'(?m)^[^#\n]*' + command)
        self.assertIn('function Get-Sha256(', script)


class WindowsAcceptanceWorkflowTests(unittest.TestCase):
    def setUp(self):
        self.text = WORKFLOW.read_text()

    def test_workflow_is_dispatch_only_and_read_only(self):
        on = self.text[self.text.index('\non:\n'):self.text.index('\npermissions:')]
        triggers = re.findall(r'^  ([a-z_]+):', on, re.M)
        self.assertEqual(triggers, ['workflow_dispatch'])
        permissions = self.text[self.text.index('\npermissions:'):self.text.index('\nconcurrency:')]
        self.assertNotIn('write', permissions)
        self.assertNotIn('secrets.', self.text)

    def test_workflow_runs_the_wrapper_on_hosted_windows_runners_and_keeps_the_zip(self):
        self.assertIn('runner: windows-2025', self.text)
        self.assertIn('runner: windows-11-arm', self.text)
        self.assertIn('shell: cmd', self.text)
        self.assertIn('call qa\\windows\\run-nvda-acceptance.bat -RustPy', self.text)
        self.assertIn('actions/upload-artifact@', self.text)
        self.assertIn('nvda-results/*.zip', self.text)
        # The release build's checksum is verified before it is tested.
        self.assertIn('SHA256SUMS', self.text)
        self.assertIn('SHA-256 mismatch', self.text)


    def test_without_mesa_the_run_checks_rustpys_own_fallback_renderer(self):
        # The default run places Mesa's opengl32.dll beside rustpy.exe; mesa=false leaves the
        # runner without an OpenGL 2 driver and passes -NoOpenGl2 to the script.
        self.assertRegex(self.text, r"      mesa:\n        description: [^\n]+\n        type: boolean\n        default: true\n")
        mesa = self.text[self.text.index('- name: Software OpenGL beside rustpy.exe'):]
        mesa = mesa[:mesa.index('\n      - name:', 1)]
        self.assertIn("&& inputs.mesa\n", mesa)
        self.assertIn('opengl32.dll', mesa)
        self.assertIn("NO_OPENGL2: ${{ !inputs.mesa && '-NoOpenGl2' || '' }}", self.text)
        self.assertIn('-OutputDir "%RESULTS%" %NO_OPENGL2%', self.text)
        # The package itself never ships an opengl32.dll.
        self.assertIn('the build under test carries its own opengl32.dll', self.text)
        script = SCRIPT.read_text()
        self.assertIn('[switch]$NoOpenGl2', script)
        self.assertIn('-NoOpenGl2 ', script[:script.index('#>')])
        # The script reads RustPy's "renderer:" log line and, without OpenGL 2, expects Direct3D 12.
        self.assertIn("'\\] renderer: ([^\\r\\n]*)'", script)
        self.assertIn("'restarting with (software rendering|Direct3D 12)|; drawing with Direct3D 12'", script)
        self.assertIn("'requires opengl 2\\.0|OpenGL 2\\.0 is not available'", script)
        checks = script[script.index('if ($NoOpenGl2) {'):]
        self.assertIn("-like 'Direct3D 12*'", checks[:checks.index('\n    }')])
        self.assertIn('the RustPy log names the renderer that draws the window', script)


class WindowsAcceptanceRendererLogTests(unittest.TestCase):
    """The log lines the script matches are the ones RustPy writes."""

    def test_rustpy_writes_the_lines_the_script_reads(self):
        source = (ROOT / 'crates/rustpy-ui/src/launch/render_fallback.rs').read_text()
        self.assertIn('log::info!("renderer: OpenGL ', source)
        self.assertIn('"renderer: Direct3D 12 (wgpu ', source)
        self.assertIn('restarting with {fallback}', source)
        self.assertIn('"Direct3D 12"', source)
        self.assertIn('"OpenGL 2.0 is not available', source)
        self.assertIn('log::warn!("{reason}; drawing with {}"', source)
        self.assertIn('"software rendering"', source)


class WindowsAcceptanceDocumentationTests(unittest.TestCase):
    def test_docs_describe_the_nvda_run(self):
        qa = (ROOT / 'qa/README.md').read_text()
        windows = (ROOT / 'qa/windows/README.md').read_text()
        self.assertNotIn('NVDA (Windows) and VoiceOver (macOS) are not covered', qa)
        self.assertIn('run-nvda-acceptance', qa)
        self.assertIn('run-nvda-acceptance.bat', windows)
        self.assertIn('windows-acceptance.yml', windows)


if __name__ == '__main__':
    unittest.main()
