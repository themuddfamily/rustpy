"""The dialog stage: input script, settings and evaluation on synthetic traces; no GUI."""
import calendar
from pathlib import Path
import re
import tempfile
import unittest

from acceptance import DIALOG_STEPS, evaluate, freeze_warnings
from driver import dialog_commands, input_commands, native_settings, read_freeze_warnings, trace_count_only

ROOT = Path(__file__).resolve().parents[2]
EPOCH = calendar.timegm((2026, 1, 10, 10, 0, 0))

# Synthetic RustPy log lines in the format of crates/rustpy-ui/src/freeze.rs.
LOG = """\
[2026-01-10T10:00:01Z INFO  rustpy_cli] started
[2026-01-10T10:00:11Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1224 ms (last action: typing). Background tasks: [].
[2026-01-10T10:00:12Z WARN  rustpy_ui::freeze] UI freeze: a frame took 1903 ms (last action: typing)
[2026-01-10T10:00:30Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1001 ms (last action: Go to File). Background tasks: [].
"""


def dialog_trace(frame_ms=12.0):
    run = dict(app_pid=40, app_pid_verified=True, app_executable_sha256="sha", binary_sha256="sha",
               app_start_epoch_ns=EPOCH*10**9-500_000_000, returncode=0, timed_out=False, gui_route="scripts/smoke.sh",
               renderer="software", stage="dialogs", freeze_warnings=[],
               script_steps=["start", *DIALOG_STEPS, "end"])
    rows = []
    def add(kind, data, seconds):
        rows.append(dict(schema=1, pid=40, epoch_ns=int((EPOCH+seconds)*1e9), kind=kind, data=data))
    add("first_frame", {}, 0.2)
    add("renderer", dict(renderer="llvmpipe (LLVM 18.1)"), 0.2)
    add("viewport", dict(first=0, last=42, laid_out=42, total_rows=201, document_lines=201, clip_height=800, line_height=20, large_file=False), 0.3)
    # One mark every 4 s from 1 s on; frames and typing samples in each step.
    for number, label in enumerate(run["script_steps"]):
        start = 1+4*number
        add("script_step", dict(label=label), start)
        add("frame", dict(ms=3.0, input=False), start+.5)
        add("frame", dict(ms=frame_ms, input=True), start+1)
    return rows, run


class DialogInputScript(unittest.TestCase):
    def test_steps_open_each_dialog_and_type_into_it(self):
        commands, marks = input_commands("dialogs")
        self.assertEqual(marks, ["start", *DIALOG_STEPS, "end"])
        self.assertEqual(commands, dialog_commands())
        def after(mark, count):
            start = commands.index("mark "+mark)
            return commands[start+1:start+1+count]
        self.assertEqual(after("settings-open", 1), ["key S ctrl alt"])
        self.assertEqual(after("settings-search", 1), ["type Accessibility"])
        # Search Everywhere is Shift pressed twice (each `key` step is one frame apart).
        self.assertEqual(after("search-everywhere", 2), ["key ShiftLeft", "key ShiftLeft"])
        self.assertTrue(after("search-everywhere-typing", 1)[0].startswith("type "))
        self.assertEqual(after("go-to-file", 1), ["key N ctrl shift"])
        self.assertEqual(after("find-action", 1), ["key A ctrl shift"])
        self.assertEqual(after("menu-open", 1), ["key F alt"])
        # Typing goes one character per frame, like a keyboard (not `typefast`).
        self.assertFalse([c for c in commands if c.startswith("typefast")])
        # Every dialog is closed again before the next one opens.
        for mark in ("search-everywhere", "go-to-file", "find-action", "menu-open"):
            start = commands.index("mark "+mark)
            self.assertIn("key Escape", commands[start-5:start], mark)

    def test_commands_are_ones_the_input_script_parser_knows(self):
        parser = (ROOT/"crates/rustpy-ui/src/input_script.rs").read_text()
        known = set(re.findall(r'^\s*"([a-z]+)"(?: \| "[a-z]+")* =>', parser, re.M))
        known |= set(re.findall(r'\| "([a-z]+)" =>', parser))
        egui_key = next(Path.home().glob(".cargo/registry/src/*/egui-0.36*/src/data/key.rs"), None)
        if egui_key:
            source = egui_key.read_text()
            body = source[source.index("pub fn from_name"):]
            names = set(re.findall(r'"(\w+)"', body[:body.index("\n    }\n")]))
        else:
            names = None
        for command in dialog_commands():
            words = command.split()
            self.assertIn(words[0], known, command)
            if words[0] == "key" and names is not None:
                self.assertIn(words[1], names, command)
                self.assertTrue(set(words[2:]) <= {"ctrl", "shift", "alt"}, command)

    def test_waits_scale_and_frames_are_written(self):
        self.assertIn("wait 3", dialog_commands(2.0))
        self.assertEqual(trace_count_only("dialogs", None), "")
        self.assertEqual(trace_count_only("native10k", None), "frame")
        self.assertEqual(trace_count_only("dialogs", "frame"), "frame")

    def test_menu_mnemonics_are_on_only_for_the_dialog_stage(self):
        project = Path("/fixture/project")
        self.assertTrue(native_settings(project, "dialogs")["menus"]["appearance"]["menu_mnemonics"])
        self.assertNotIn("menus", native_settings(project, "native10k"))
        self.assertEqual(native_settings(project, "dialogs")["trusted_projects"], [str(project.resolve())])


class DialogEvaluation(unittest.TestCase):
    def checks(self, rows, run):
        result = evaluate(rows, run)
        return result, {c["name"]: c for c in result["checks"]}

    def test_responsive_dialogs_pass_and_report_each_step(self):
        rows, run = dialog_trace()
        result, checks = self.checks(rows, run)
        self.assertEqual(result["status"], "pass", [c for c in result["checks"] if not c["passed"]])
        observed = checks["worst_frame_ms:settings-search"]["observed"]
        self.assertEqual((observed["worst_frame_ms"], observed["worst_input_frame_ms"], observed["input_frames"], observed["frames"]), (12.0, 12.0, 1, 2))
        self.assertTrue(checks["dialog_freezes"]["passed"])

    def test_a_freeze_warning_fails_with_its_step(self):
        rows, run = dialog_trace()
        # Began by 10.776 s after the epoch: the settings-search step (9..13 s).
        run["freeze_warnings"] = freeze_warnings(LOG)
        result, checks = self.checks(rows, run)
        self.assertEqual(result["status"], "fail")
        self.assertFalse(checks["dialog_freezes"]["passed"])
        self.assertEqual([(f["step"], f["ms"], f["action"]) for f in checks["dialog_freezes"]["observed"]],
                         [("settings-search", 1903, "typing"), ("menu-open", 1001, "Go to File")])

    def test_a_slow_frame_fails_and_an_unread_log_is_not_a_pass(self):
        rows, run = dialog_trace(frame_ms=1500.0)
        _, checks = self.checks(rows, run)
        self.assertFalse(checks["worst_frame_ms:go-to-file"]["passed"])
        rows, run = dialog_trace()
        run["freeze_warnings"] = None
        _, checks = self.checks(rows, run)
        self.assertFalse(checks["dialog_freezes"]["passed"])

    def test_count_only_frames_and_unreached_steps_fail(self):
        rows, run = dialog_trace()
        _, checks = self.checks([r for r in rows if r["kind"] != "frame"], run)
        self.assertFalse(checks["frame_rows"]["passed"])
        rows = [r for r in rows if not (r["kind"] == "script_step" and r["data"]["label"] == "menu-open")]
        _, checks = self.checks(rows, run)
        self.assertEqual(checks["worst_frame_ms:menu-open"]["observed"], "not reached")


class FreezeLog(unittest.TestCase):
    def test_watchdog_and_frame_warnings_are_one_freeze(self):
        found = freeze_warnings(LOG)
        self.assertEqual([(f["ms"], f["ended"]) for f in found], [(1903, True), (1001, False)])
        # The frame's warning says it began in 10.097..11.097, the watchdog's in 9.776..10.776.
        self.assertAlmostEqual(found[0]["earliest_epoch_s"], EPOCH+12-1.903)
        self.assertAlmostEqual(found[0]["latest_epoch_s"], EPOCH+12-1.224)

    def test_a_shorter_frame_after_a_watchdog_warning_is_another_freeze(self):
        log = ("[2026-01-10T10:00:16Z WARN  rustpy_ui::freeze] UI freeze: the UI thread has been busy for 1244 ms (last action: typing). Background tasks: [].\n"
               "[2026-01-10T10:00:18Z WARN  rustpy_ui::freeze] UI freeze: a frame took 1071 ms (last action: typing)\n")
        self.assertEqual([(f["ms"], f["ended"]) for f in freeze_warnings(log)], [(1244, False), (1071, True)])

    def test_rotated_logs_are_read_oldest_first(self):
        with tempfile.TemporaryDirectory() as directory:
            logs = Path(directory)
            (logs/"rustpy.log.1").write_text(LOG.splitlines()[2]+"\n")
            (logs/"rustpy.log").write_text(LOG.splitlines()[3]+"\n")
            self.assertEqual([f["ms"] for f in read_freeze_warnings(logs)], [1903, 1001])

    def test_rustpy_writes_the_lines_that_are_read(self):
        source = (ROOT/"crates/rustpy-ui/src/freeze.rs").read_text()
        self.assertIn('"UI freeze: the UI thread has been busy for {} ms (last action: {}). {}"', source)
        self.assertIn('"UI freeze: a frame took {} ms (last action: {})"', source)


if __name__ == "__main__":
    unittest.main()
