"""Wiring of the Windows GUI and NVDA acceptance script, its .bat wrapper and its workflow.

The script itself runs only on Windows (a hosted runner or the owner's PC); these checks pin
what must not drift: Windows PowerShell 5.1 compatibility, the private portable NVDA, the
isolated RustPy configuration, the input script RustPy parses, and a dispatch-only workflow.
"""
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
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


def powershell():
    """Windows PowerShell or PowerShell 7 for the script's pure helpers, if this machine has one."""
    for name in ('pwsh', 'powershell.exe'):
        found = shutil.which(name)
        if found:
            return found
    wsl = '/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe'
    return wsl if os.path.exists(wsl) else None


def native_path(shell, path):
    # Windows PowerShell started from WSL needs a Windows path to the files.
    if shell.endswith('.exe') and shutil.which('wslpath'):
        return subprocess.run(['wslpath', '-w', str(path)], check=True, capture_output=True, text=True).stdout.strip()
    return str(path)


# Synthetic logs in the formats RustPy and NVDA write. Times in the NVDA log are written as
# @@<seconds>@@ after 2026-01-10T10:00:00Z and become the machine's local clock times.
RUSTPY_LOG = """\
[2026-01-10T10:00:01Z INFO  rustpy_cli] RustPy started
[2026-01-10T10:00:03Z DEBUG rustpy_core::tasks] background task 'Indexing' Finished after 3 ms
[2026-01-10T10:00:04Z DEBUG rustpy_core::tasks] background task 'Discovering framework metadata' Finished after 1349 ms
[2026-01-10T10:00:04Z DEBUG rustpy_core::tasks] background task 'Analyzing util.py' Cancelled after 80 ms
[2026-01-10T10:00:05Z DEBUG rustpy_ui::app::analysis_jobs] analysis of C:\\Users\\Public\\work\\project\\main.py took 296 ms (0 problems, 1 hints; 3 runs, 0 cache hits, 1 cached, 1214 retained bytes)
[2026-01-10T10:00:10Z DEBUG rustpy_ui::freeze] frames with input: n=7 p50=2 ms p95=7 ms max=10 ms
[2026-01-10T10:00:12Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1249 ms (last action: typing). Background tasks: [].
[2026-01-10T10:00:13Z WARN  rustpy_ui::freeze] UI freeze: a frame took 2645 ms (last action: typing)
[2026-01-10T10:00:21Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1224 ms (last action: typing). Background tasks: [].
[2026-01-10T10:00:22Z DEBUG rustpy_ui::freeze] frames with input: n=14 p50=3 ms p95=12 ms max=1903 ms
[2026-01-10T10:00:22Z WARN  rustpy_ui::freeze] UI freeze: a frame took 1903 ms (last action: typing)
[2026-01-10T10:00:32Z DEBUG rustpy_ui::freeze] frames with input: n=5 p50=1 ms p95=2 ms max=2 ms
[2026-01-10T10:00:44Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1244 ms (last action: typing). Background tasks: [].
[2026-01-10T10:00:46Z WARN  rustpy_ui::freeze] UI freeze: a frame took 1071 ms (last action: typing)
[2026-01-10T10:00:50Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1001 ms (last action: Find Action). Background tasks: [].
"""

NVDA_LOG = """\
INFO - __main__ (@@0.000@@) - MainThread (100):
Starting NVDA version 2026.3.2 AMD64
DEBUGWARNING - NVDAObjects.UIA.winConsoleUIA._DiffBasedWinTerminalUIA.event_UIA_notification (@@1.000@@) - MainThread (100):
Notification event blocked to avoid double-report: {'displayString': 'PASS  console line'}
IO - speech.speech.speak (@@1.001@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'PASS  console line', CancellableSpeech (still valid)]
IO - speech.speech.speak (@@3.000@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'project - main.py - RustPy', 'window', CancellableSpeech (still valid)]
IO - inputCore.InputManager.executeGesture (@@10.000@@) - winInputHook (101):
Input: kb(desktop):control+alt+s
IO - speech.speech.speak (@@10.180@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'Settings', 'window', CancellableSpeech (still valid)]
IO - inputCore.InputManager.executeGesture (@@20.000@@) - winInputHook (101):
Input: kb(desktop):shift+a
IO - inputCore.InputManager.executeGesture (@@20.040@@) - winInputHook (101):
Input: kb(desktop):c
IO - speech.speech.speak (@@21.900@@) - MainThread (100):
Speaking [CharacterModeCommand(True), 'A', EndUtteranceCommand(), CharacterModeCommand(False)]
IO - speech.speech.speak (@@25.000@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'New notification from Mailer, Sender Name, sender@example.org wrote: lunch?', CancellableSpeech (still valid)]
IO - inputCore.InputManager.executeGesture (@@30.000@@) - winInputHook (101):
Input: kb(desktop):tab
IO - speech.speech.speak (@@30.050@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'someone@otherhost: ~', 'terminal', CancellableSpeech (still valid)]
DEBUGWARNING - RPC process 4242 (OtherApp.exe) (@@30.100@@) - Dummy-3 (102):
private text of another program
IO - speech.speech.speak (@@31.100@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'OK', 'button', CancellableSpeech (still valid)]
IO - speech.speech.speak (@@33.000@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'write to a.b@c.example', CancellableSpeech (still valid)]
IO - inputCore.InputManager.executeGesture (@@35.010@@) - winInputHook (101):
Input: kb(desktop):escape
IO - inputCore.InputManager.executeGesture (@@37.010@@) - winInputHook (101):
Input: kb(desktop):control+home
IO - inputCore.InputManager.executeGesture (@@37.290@@) - winInputHook (101):
Input: kb(desktop):downArrow
IO - speech.speech.speak (@@37.330@@) - MainThread (100):
Speaking [LangChangeCommand ('en'), 'Line 2', CancellableSpeech (still valid)]
INFO - core.main (@@40.000@@) - MainThread (100):
NVDA exiting
"""

SPEC = {
    # RustPy is process 200, NVDA 300; 50 is the console window and 999 another program.
    'ours': [200, 300],
    'foreground': [{'at': 0.5, 'pid': 50}, {'at': 2.5, 'pid': 200}, {'at': 9.9, 'pid': 0}, {'at': 10.05, 'pid': 200},
                   {'at': 30.02, 'pid': 999}, {'at': 31.0, 'pid': 200}],
    'stops': [{'stop': 'Ctrl+Alt+S opens Settings', 'sent': 9.98, 'ended': 11.16},
              {'stop': 'Settings: type a word', 'sent': 11.24, 'ended': 14.0},
              {'stop': 'Settings: filter pages for Accessibility', 'sent': 19.99, 'ended': 23.0},
              {'stop': 'Settings: Tab', 'sent': 29.99, 'ended': 32.0},
              {'stop': 'Escape, nothing said', 'sent': 35.0, 'ended': 36.0},
              {'stop': 'editor: Down reads the next line', 'sent': 37.0, 'ended': 39.0},
              {'stop': 'startup, no key', 'sent': None, 'ended': 5.0}],
    'trace': {'start': -1.0, 'first_frame': 0.5, 'marks': [['startup', 5.0], ['settings', 21.0]], 'end': 55.0},
    'renderers': ['OpenGL 3.3.0 NVIDIA 621.47, NVIDIA GeForce RTX 5070 Ti/PCIe/SSE2 (NVIDIA Corporation)',
                  'OpenGL 4.6 (Core Profile) Mesa 26.3.1, llvmpipe (LLVM 23.1.6, 256 bits) (Mesa)',
                  'Direct3D 12 (wgpu Dx12 backend), Microsoft Basic Render Driver (CPU, software), driver 10.0'],
}

DRIVER = r"""
param($Dir)
$ErrorActionPreference = 'Stop'
. (Join-Path $Dir 'helpers.ps1')
$BaseUtc = New-Object DateTime 2026, 1, 10, 10, 0, 0, ([DateTimeKind]::Utc)
$Base = $BaseUtc.ToLocalTime()
function At([double]$S) { return $Base.AddSeconds($S) }
function UnixMs([double]$S) { return ($BaseUtc.AddSeconds($S) - $UnixEpoch).TotalMilliseconds }
$Spec = [IO.File]::ReadAllText((Join-Path $Dir 'spec.json')) | ConvertFrom-Json
$Stops = @($Spec.stops | ForEach-Object {
    [ordered]@{ stop = $_.stop; began = (At 0).ToString('o'); sent = $(if ($null -ne $_.sent) { (At $_.sent).ToString('o') } else { '' }); ended = (At $_.ended).ToString('o') }
})
$Nvda = [regex]::Replace([IO.File]::ReadAllText((Join-Path $Dir 'nvda.log')), '@@([\d.]+)@@', { param($M) (At ([double]$M.Groups[1].Value)).ToString('HH:mm:ss.fff', $Invariant) })
$Entries = Get-NvdaEntries $Nvda $Base
$Ours = @{}; foreach ($P in $Spec.ours) { $Ours[[int]$P] = $true }
$Timeline = Resolve-Foreground @($Spec.foreground | ForEach-Object { [pscustomobject]@{ time = (At $_.at); pid = $_.pid } }) $Ours
$Log = [IO.File]::ReadAllText((Join-Path $Dir 'rustpy.log'))
$T = $Spec.trace
$Trace = @("{`"schema`":1,`"pid`":7,`"epoch_ns`":$([long](UnixMs $T.first_frame) * 1000000),`"kind`":`"first_frame`",`"data`":{}}")
foreach ($M in $T.marks) { $Trace += "{`"schema`":1,`"pid`":7,`"epoch_ns`":$([long](UnixMs $M[1]) * 1000000),`"kind`":`"script_step`",`"data`":{`"label`":`"$($M[0])`"}}" }
$StepsA = Get-TraceSteps ($Trace -join "`n") (UnixMs $T.start) (UnixMs $T.end)
$PartA = Get-PartTimings $Log $StepsA.steps 1800
$PartA.first_frame_ms = $StepsA.first_frame_ms
$Limits = @($Spec.renderers | ForEach-Object { Get-SpeechLatencyLimit $_ 0 })
$Filtered = Format-NvdaLog $Entries $Timeline
[ordered]@{
    part_a = $PartA
    part_b = (Get-PartTimings $Log (Get-StopSteps $Stops) 2100)
    latency = (Get-LatencySummary (Measure-SpeechLatency $Stops $Entries $Timeline) $Limits[0])
    limits = $Limits
    override = (Get-SpeechLatencyLimit $Spec.renderers[2] 2500)
    nvda_log = $Filtered
    sources = @(
        (Format-BuildSource ([ordered]@{ kind = 'folder'; exe_sha256 = ('ab' * 32) })),
        (Format-BuildSource ([ordered]@{ kind = 'release'; release = 'v1.0.1'; asset = 'rustpy-1.0.1-windows-x86_64-portable.zip'; exe_sha256 = ('cd' * 32) })),
        (Format-BuildSource ([ordered]@{ kind = 'exe'; exe_sha256 = '' }))
    )
} | ConvertTo-Json -Depth 8
"""


class WindowsAcceptanceTimingTests(unittest.TestCase):
    """The script's pure helpers, run by PowerShell on synthetic logs (skipped without one)."""

    @classmethod
    def setUpClass(cls):
        shell = powershell()
        if not shell:
            raise unittest.SkipTest('no PowerShell on this machine')
        text = SCRIPT.read_text(encoding='utf-8')
        helpers = text[text.index('# BEGIN pure helpers'):text.index('# END pure helpers')]
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            (work / 'helpers.ps1').write_text(helpers, encoding='ascii')
            (work / 'driver.ps1').write_text(DRIVER, encoding='ascii')
            (work / 'rustpy.log').write_text(RUSTPY_LOG, encoding='ascii')
            (work / 'nvda.log').write_text(NVDA_LOG, encoding='ascii')
            (work / 'spec.json').write_text(json.dumps(SPEC), encoding='ascii')
            done = subprocess.run([shell, '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File',
                                   native_path(shell, work / 'driver.ps1'), native_path(shell, work)],
                                  capture_output=True, text=True, timeout=120)
        if done.returncode:
            raise AssertionError(done.stdout + done.stderr)
        cls.out = json.loads(done.stdout)

    def test_freezes_are_merged_and_mapped_to_the_step_that_ran(self):
        freezes = self.out['part_b']['freezes']
        # The watchdog's "busy" warning and the frame's own warning are one freeze.
        # A frame shorter than what the watchdog saw is another freeze.
        self.assertEqual([(f['ms'], f['ended']) for f in freezes], [(2645, True), (1903, True), (1244, False), (1071, True), (1001, False)])
        # Both warnings together: it began between 10.751 and 11.355 s, so after the typing
        # started at 11.24 s (the previous stop ended at 11.16 s).
        self.assertEqual(freezes[0]['step'], 'Settings: type a word')
        self.assertEqual(freezes[1]['step'], 'Settings: filter pages for Accessibility')
        self.assertEqual(freezes[1]['action'], 'typing')
        self.assertIn('1903 ms during Settings: filter pages for Accessibility, last action: typing', freezes[1]['text'])
        # Still busy when last seen, well after the last stop ended.
        self.assertEqual(freezes[4]['step'], 'after editor: Down reads the next line')
        part_a = self.out['part_a']
        self.assertEqual([f['step'] for f in part_a['freezes']], ["tour step 'settings'"] * 2 + ['after the tour (exit)'] * 3)
        self.assertEqual(part_a['first_frame_ms'], 1500)
        self.assertEqual(part_a['window_ms'], 1800)

    def test_input_frames_and_slow_tasks_are_summarized(self):
        frames = self.out['part_b']['input_frames']
        self.assertEqual((frames['windows'], frames['frames'], frames['worst_ms'], frames['p95_ms'], frames['p50_ms']), (3, 26, 1903, 12, 2))
        self.assertEqual(frames['worst_at'], '10:00:22Z')
        tasks = self.out['part_b']['slowest_tasks']
        self.assertEqual([(t['name'], t['ms']) for t in tasks][:2], [('Discovering framework metadata', 1349), ('Analyzing util.py', 80)])
        self.assertEqual(tasks[1]['state'], 'Cancelled')
        # Only the file name of an analysis, not the path.
        self.assertEqual(self.out['part_b']['slowest_analyses'], [{'file': 'main.py', 'ms': 296, 'at': '10:00:05Z'}])

    def test_key_to_speech_latency_per_stop_ignores_other_programs(self):
        latency = self.out['latency']
        by_stop = {m['stop']: m for m in latency['measured']}
        self.assertEqual(by_stop['Ctrl+Alt+S opens Settings']['latency_ms'], 180)
        self.assertEqual(by_stop['Ctrl+Alt+S opens Settings']['key'], 'control+alt+s')
        # From the last character typed before anything was said to the echo.
        self.assertEqual(by_stop['Settings: filter pages for Accessibility']['latency_ms'], 1860)
        self.assertEqual(by_stop['Settings: filter pages for Accessibility']['key'], 'c')
        # Speech while another program had the foreground does not count.
        self.assertEqual(by_stop['Settings: Tab']['latency_ms'], 1100)
        self.assertEqual(by_stop['Settings: Tab']['speech'], 'OK button')
        self.assertIsNone(by_stop['Escape, nothing said']['latency_ms'])
        # The script's pause between two keys is not counted when the first is not answered.
        self.assertEqual((by_stop['editor: Down reads the next line']['latency_ms'], by_stop['editor: Down reads the next line']['key']), (40, 'downArrow'))
        self.assertEqual((by_stop['editor: Down reads the next line']['keys'], by_stop['editor: Down reads the next line']['answered']), (2, 1))
        self.assertNotIn('startup, no key', by_stop)
        self.assertEqual((latency['stops'], latency['without_speech'], latency['worst_ms']), (4, 1, 1860))
        self.assertEqual(latency['worst_stop'], 'Settings: filter pages for Accessibility')
        self.assertEqual([s['stop'] for s in latency['slow']], ['Settings: filter pages for Accessibility', 'Settings: Tab'])

    def test_latency_limit_follows_the_renderer(self):
        self.assertEqual([limit['ms'] for limit in self.out['limits']], [500, 1000, 5000])
        self.assertEqual(self.out['override'], {'ms': 2500, 'reason': 'set with -SpeechLatencyWarnMs'})
        self.assertEqual(self.out['latency']['limit_ms'], 500)

    def test_bundled_nvda_log_keeps_only_rustpy_and_nvda(self):
        log = self.out['nvda_log']
        text = log['text']
        for kept in ('Starting NVDA version 2026.3.2', "'Settings', 'window'", "'OK', 'button'", 'NVDA exiting',
                     'Input: kb(desktop):control+alt+s', 'write to <address>'):
            self.assertIn(kept, text)
        # The console window's text, another program's speech, its process name and a Windows
        # notification with an address are gone.
        for removed in ('console line', 'someone', 'otherhost', 'OtherApp', 'private text', 'Mailer', 'Sender Name',
                        'sender@example.org', 'lunch', 'a.b@c.example'):
            self.assertNotIn(removed, text)
        self.assertIn('(2 log entries from', text)
        self.assertIn('removed: another program was in the foreground)', text)
        self.assertIn('(a Windows notification of another program, removed)', text)
        self.assertEqual((log['removed'], log['notifications']), (4, 1))

    def test_build_under_test_is_described_without_empty_fields(self):
        folder, release, exe = self.out['sources']
        self.assertEqual(folder, 'rustpy.exe from the given folder; SHA-256 abababababab...')
        self.assertEqual(release, 'release v1.0.1, rustpy-1.0.1-windows-x86_64-portable.zip; rustpy.exe SHA-256 cdcdcdcdcdcd...')
        self.assertNotIn('  ', exe)


class WindowsAcceptanceResponsivenessWiringTests(unittest.TestCase):
    def setUp(self):
        self.text = SCRIPT.read_text(encoding='utf-8')

    def test_script_version_and_latency_option(self):
        self.assertRegex(self.text, r'(?m)^\$ScriptVersion = 2$')
        self.assertIn('[int]$SpeechLatencyWarnMs = 0', self.text)
        self.assertIn('-SpeechLatencyWarnMs <ms>', self.text[:self.text.index('#>')])

    def test_a_freeze_fails_and_slow_speech_warns(self):
        freezes = self.text[self.text.index('function Check-Freezes'):self.text.index('function Check-SpeechLatency')]
        self.assertIn('Check $Part (-not $List.Count)', freezes)
        speech = self.text[self.text.index('function Check-SpeechLatency'):self.text.index('function Say-Timings')]
        self.assertIn("'warn'", speech)
        self.assertNotIn("'fail'", speech)
        for part in ("Check-Freezes 'A' $Timings.part_a.freezes", "Check-Freezes 'B' $Timings.part_b.freezes"):
            self.assertIn(part, self.text)
        self.assertIn('$Results.timings = $Timings', self.text)
        self.assertIn('Say-Timings $Timings', self.text)

    def test_tour_types_in_the_settings_search_field(self):
        tour = re.search(r'\$Tour = @\((.*?)\n    \)', self.text, re.S).group(1)
        self.assertIn("'key S ctrl alt', 'wait 2.5', 'type Accessibility'", tour)

    def test_only_filtered_nvda_speech_reaches_results_and_bundle(self):
        self.assertNotIn("Write-Utf8 (Join-Path $Bundle 'nvda.log') (Read-Shared", self.text)
        self.assertIn('$Filtered = Format-NvdaLog (Get-NvdaEntries', self.text)
        speech = self.text[self.text.index('function Read-Speech'):self.text.index('function Stop-Nvda')]
        self.assertIn('Test-OursAt $Timeline', speech)
        self.assertIn('Test-ForeignNotification $Said', speech)
        notice = self.text[self.text.index('Say "Collected:'):self.text.index('Say "Please do not use')]
        for words in ('while RustPy or NVDA was in the foreground', 'Windows notifications of other programs are removed',
                      'taken only while it is in front'):
            self.assertIn(words, ' '.join(re.findall(r'Say "([^"]*)"', notice)))
        shot = self.text[self.text.index('function Save-Shot'):]
        self.assertLess(shot.index('ForegroundPid()'), shot.index('CopyFromScreen'))

    def test_work_folder_is_released_before_it_is_removed(self):
        remove = self.text[self.text.index('function Remove-WorkFolder'):self.text.index('# Keyboard route')]
        self.assertIn('Stop-WorkProcesses', remove)
        self.assertIn('NudgeAllWindows()', remove)
        self.assertIn('Get-WorkFolderUsers', remove)
        self.assertIn('PostMessage(new IntPtr(0xFFFF), 0,', self.text)
        self.assertIn('if ($Work -and (Test-Path -LiteralPath $Work)) { Remove-WorkFolder }', self.text)

    def test_rustpy_writes_the_timing_lines_the_script_reads(self):
        freeze = (ROOT / 'crates/rustpy-ui/src/freeze.rs').read_text()
        self.assertIn('"UI freeze: the UI thread has been busy for {} ms (last action: {}). {}"', freeze)
        self.assertIn('"UI freeze: a frame took {} ms (last action: {})"', freeze)
        self.assertIn('"frames with input: n={} p50={} ms p95={} ms max={} ms"', freeze)
        tasks = (ROOT / 'crates/rustpy-core/src/tasks.rs').read_text()
        self.assertIn('"background task \'{}\' {:?} after {} ms"', tasks)
        analysis = (ROOT / 'crates/rustpy-ui/src/app/analysis_jobs.rs').read_text()
        self.assertIn('"analysis of {} took {ms} ms (', analysis)


class WindowsAcceptanceMachineTests(unittest.TestCase):
    def test_processor_is_recorded_and_announced_with_what_is_collected(self):
        # Speech latency with CPU rendering varies with the machine; a slow run must be
        # attributable to it.
        text = SCRIPT.read_text(encoding='utf-8')
        self.assertIn('Get-CimInstance Win32_Processor', text)
        self.assertIn('Say "Processor: ', text)
        self.assertRegex(text, r'Say "Collected:[^\n]*processor, memory size')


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
