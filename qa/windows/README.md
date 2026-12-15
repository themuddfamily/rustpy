# Windows acceptance packs

Hand-run checks of RustPy's Windows-only behaviour on a real Windows 10/11 host.
The GUI and NVDA check below needs only its two script files. Each numbered
pack is a folder with cross-built helper executables and a PowerShell
script. The script computes the expected answer from Windows itself (registry,
`py`, the browsers, Windows Installer), runs RustPy's real code through the
helpers, prints `PASS`/`FAIL`/`SKIP` lines and saves a summary and a JSON
report next to itself. Nothing persistent changes outside the script's own
temporary folder, which is deleted at the end.

Run from a normal (non-admin) PowerShell window in the pack folder.

## GUI and NVDA screen-reader acceptance

Files: `run-nvda-acceptance.bat` and `run-nvda-acceptance.ps1` (no pack to
build: the script downloads what it needs). It checks the interactive GUI and
the screen reader on a real Windows desktop and writes one zip to send back.

### How to run it (owner's PC)

1. Download `run-nvda-acceptance.bat` and `run-nvda-acceptance.ps1` from the
   `qa/windows` folder on GitHub into the same folder (for example
   `Downloads`). If Windows asks whether to run the .bat file, choose Run.
2. Quit NVDA if it is running (NVDA+Q). The script starts its own private
   copy and refuses to run while another NVDA is active.
3. Double-click `run-nvda-acceptance.bat`. It takes about five minutes; a
   RustPy window opens and is driven by the script. Do not use the keyboard or
   mouse until the console says it has finished. Nothing is heard: the private
   NVDA uses its silent synthesizer and only logs what it would say.
4. Send back the zip whose path is printed at the end
   (`Desktop\rustpy-nvda-acceptance-<date>.zip`).

The console ends with a list of checks: PASS, FAIL, WARN (a known
accessibility gap that is reported but does not fail the run, such as the
menus being exposed as buttons) and INFO.

From a PowerShell window the same run is

    powershell -ExecutionPolicy Bypass -File .\run-nvda-acceptance.ps1

| Option | Effect |
| --- | --- |
| `-RustPy <zip, folder or rustpy.exe>` | test this build (default: the latest release's portable zip for the machine's architecture, checked against the release's `SHA256SUMS`) |
| `-OutputDir <dir>` | where the result folder and zip go (default: the Desktop) |
| `-SkipNvda` | no NVDA: the GUI and UI Automation checks only (also the way to run it while your own NVDA is on) |
| `-KeepNvda` | keep the portable NVDA folder for manual checks |
| `-Audible` | let the private NVDA speak with its default voice |
| `-NvdaInstaller <exe>` | use an already downloaded `nvda_2026.3.2.exe` (the SHA-256 must match) |
| `-NoOpenGl2` | the machine has no OpenGL 2.0 driver: also check that RustPy draws with Direct3D 12 |
| `-SpeechLatencyWarnMs <ms>` | warn when NVDA takes longer to answer a key press (default by renderer, see below) |

Exit code 0: all checks passed; 1: a check failed; 2: the run could not be set
up (for example no download); 3: refused because NVDA is running.

### What it checks

- **Part A, GUI.** RustPy starts with a fresh `RUSTPY_CONFIG_DIR` (and system
  and log folders) on a throw-away project of three files; the script waits for
  the main window through UI Automation and replays a tour with RustPy's own
  `--input-script`: Find Action, Settings, Go to File, opening a file, typing,
  the completion popup, typing in the Settings search field, the File menu,
  the Project and Structure tool windows and the terminal. Each `mark` of the script appears in RustPy's performance
  trace, and the script takes a screenshot of the window at that moment. RustPy
  must take its own final screenshot, exit by itself with code 0 and leave no
  child process (the terminal's shell included). Windows build, display scale
  and DPI, graphics adapter and the OpenGL version, renderer and vendor that
  RustPy logged are recorded.
- **Part B, accessibility.** A portable NVDA 2026.3.2 (installer downloaded
  from NV Access's GitHub release, SHA-256 pinned) is created in the work
  folder with `--create-portable-silent` and run with a private configuration
  (`-c`, silent synthesizer, no braille, no mouse tracking, no update check),
  `--log-file`, log level input/output (`-l 12`, which logs every
  `Speaking [...]` sequence), `--no-sr-flag` (the system screen-reader flag
  is left alone) and `--disable-addons`. RustPy starts again and the script
  moves the focus with real key presses (`SendInput`), only while the RustPy
  window is in front: the editor (line reading, typed characters), the Project
  tree, the File menu (Alt+F), Find Action, Settings (search field, the
  Accessibility page, the check boxes and combo boxes on the way, the
  "Test notification announcement" button and the notification it announces
  through a live region, Shift+Tab staying inside the modal dialog) and Go to
  Line. For each stop it records what NVDA spoke and what UI Automation reports
  as focused (role, name, toggle state, value) and checks the expected name,
  role and state phrases. It dumps the UI Automation tree (names, control
  types, states, shortcuts, bounds) of the main window and of the File menu,
Find Action, Settings and Go to Line, fails on any control (button, edit, check
box, ...) without a name and warns about unnamed focusable containers. It
opens the terminal and closes the window (`WM_CLOSE`): the "Exit RustPy"
question must take the focus on "Terminate and Exit", and Space must exit
RustPy with code 0 and leave no child process. The portable NVDA is quit with its own
  `-q` and deleted.
- **Timings.** For both parts: the time from the process start to the main
  window (and, in Part A, to RustPy's first frame); every UI freeze RustPy
  logged (`UI freeze: ...`, the UI thread busy for 1 s or more) with its
  duration, the last action and the script step that was running (a tour step
  between two marks in Part A, a stop in Part B); the worst input frame, the
  highest p95 and the median p50 of RustPy's `frames with input` summaries;
  the slowest background tasks and analyses. In Part B, for every stop that
  sent keys, the time from each key press NVDA logged to the next thing it said
  with RustPy in front (the longest per stop; when the script sends several
  keys before anything is said, such as the letters of a typed word, from the
  last of them). Any freeze **fails** its part's check. A stop slower than the
  speech limit is a **warning**: 500 ms with a graphics driver,
  1000 ms with software OpenGL (llvmpipe), 5000 ms when RustPy draws on the
  CPU (WARP, softpipe), or `-SpeechLatencyWarnMs`. Measured without a freeze,
  the slowest key took 0.26 s on a PC with a graphics driver, 0.28 s with
  llvmpipe on a hosted runner and 3.8 s with WARP; the 1.9 s freeze when
  typing in the Settings search field took 1.4 to 2.2 s. The timings are in
  `results.json` (`timings`) and at the end of `summary.txt`.

The zip holds `results.json` (every check with pass/fail, every stop with its
speech and focus, the timings, machine information), `summary.txt` (the console
output), `nvda.log`, `uia-*.txt`, `screenshots/*.png`, RustPy's logs
(`rustpy-a.log`, `rustpy-b.log`) and the input script. Work files live in
`C:\Users\Public\rustpy-nvda-acceptance-*` so that window titles, logs and
screenshots do not contain your user name; your user name, profile path and
computer name are replaced in the text files.

NVDA reads whatever is in front, and Windows notifications too. The script
samples which process owns the foreground window every 25 ms, and only what
NVDA said, the keys it saw and its warnings while RustPy or NVDA was in front
reach `nvda.log` and `results.json`; every run of entries written while another
program (or the script's own console window) was in front is replaced by one
line saying how many were removed. NVDA's start-up and shutdown lines are kept.
Speech that is Windows' announcement of another program's notification ("New
notification from ...") is removed even with RustPy in front, and mail-style
addresses are hidden. Screenshots are taken only while RustPy is in front.

The work folder is deleted at the end. Programs started from it that still
run are stopped first; NVDA's helper library is loaded into other programs
while NVDA runs, so the script asks every window to handle a message (which
makes Windows unload it) and retries for about 15 seconds. If the folder still
cannot be removed, the script names the programs that have one of its files
loaded.

### On GitHub Actions

`.github/workflows/windows-acceptance.yml` (Actions > Windows acceptance > Run
workflow) runs the same `.bat` under Windows PowerShell 5.1 on `windows-2025`
(and, with `arm64` ticked, `windows-11-arm`) against the latest release's x64
portable zip or, with `run_id`, the x64 package artifact of a release-workflow
run or CI's x64 test package, and keeps the zip as an artifact. Hosted runners
have no OpenGL 2 driver, so by default that workflow alone places Mesa's
`opengl32.dll` beside `rustpy.exe` (llvmpipe on x64) to check the OpenGL
renderer. With the `mesa` input unticked it does not, and the script runs with
`-NoOpenGl2`: RustPy must notice that OpenGL 2 is missing, switch to its
Direct3D 12 renderer (WARP, Windows' software rasteriser, on the runner), run
the whole tour and name `renderer: Direct3D 12` in its log. The script also
checks in every run that the log names the renderer. Mesa publishes no Windows arm64 build,
so the ARM64 leg runs the x64 package under Windows 11's x64 emulation with
Mesa's softpipe: it checks Windows 11 and NVDA on ARM64, not the native arm64
binary. That leg is experimental and does not fail the workflow (softpipe is
slow, and the image's shell can keep the foreground). Run the script on an
ARM64 PC for the native build.

### What only a person can judge

The script proves that NVDA receives names, roles, states and announcements;
it cannot judge whether the spoken output is pleasant and efficient to work
with (verbosity, order, repetition), how fast it feels with a real voice,
braille output, NVDA's browse/review cursors and object navigation, high
contrast and magnification, or the GPU-rendered window on real hardware and
high-DPI monitors (the hosted runners draw with software OpenGL at 100%). An
owner's run on a PC adds the real graphics driver, display scale and keyboard
layout; listening with `-Audible -KeepNvda` covers the rest.

## Pack 1: interpreter discovery

`run-windows-acceptance.ps1` + `windows_acceptance.exe`
(`crates/rustpy-project/examples/windows_acceptance.rs`): Windows registry
(PEP 514), `py` launcher and WSL distribution discovery and probing.

    powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance.ps1

## Chromium launch diagnostic

Files: `run-chromium-diagnostic.ps1`, `windows_chromium_diagnostic.exe`
(`crates/rustpy-ui/examples/windows_chromium_diagnostic.rs`); assembled alone
by `qa/windows/assemble-chromium-diagnostic.sh <dir>` and also part of pack 2.

    powershell -ExecutionPolicy Bypass -File .\run-chromium-diagnostic.ps1

Launches Edge and Chrome headless (throw-away profiles under `%TEMP%`) in
several ways: plain `CreateProcess` without a job (also with
`--do-not-de-elevate` and with the ConPTY `TERM` variables), the external-tool
`ProcessOwner` job, the Run tool's Program session with and without
"Emulate terminal" (ConPTY), kill-on-close jobs with and without
`JOB_OBJECT_LIMIT_BREAKAWAY_OK` that survive the first process's exit, and the
launcher session that Open in browser / Open URL use. For each it records the
page request and JavaScript beacon, the first process's exit code and time,
every process of the run (by parent and by profile folder) with its job
membership, and the tail of `chrome_debug.log`; everything is ended
afterwards. `-Browsers edge`, `-Modes plain,launcher`, `-Timeout 30` and
`-KeepTemp` narrow or extend it. Send back `chromium-diagnostic-summary.txt`
and `chromium-diagnostic-report.json`.

## Pack 2: Add Interpreter flows, Web Browsers and Preview, MSI

Files: `run-windows-acceptance-2.ps1`, `run-chromium-diagnostic.ps1`, `windows_interpreter_acceptance.exe`
(`crates/rustpy-project/examples/windows_interpreter_acceptance.rs`),
`windows_browser_acceptance.exe`
(`crates/rustpy-ui/examples/windows_browser_acceptance.rs`),
`windows_chromium_diagnostic.exe`, the release
`rustpy.exe` (its PDB only with `INCLUDE_PDB=1`), `rustpy.wxs`, `THIRD-PARTY-NOTICES.txt`,
`pack-info.txt`.

    powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance-2.ps1
    powershell -ExecutionPolicy Bypass -File .\run-windows-acceptance-2.ps1 -Gui -Distro Ubuntu

| Option | Effect |
| --- | --- |
| `-Python C:\Python314\python.exe` | base interpreter for new environments (default: that path when it exists, else the `py` default) |
| `-Distro <name>` | also add the WSL distribution's `python3` through Add Interpreter › WSL |
| `-Gui` | also open the real RustPy window for about 20 seconds (it closes itself) to check the WebView2 built-in preview |
| `-SkipMsiInstall` | build and validate the MSI, do not install it |
| `-KeepTemp` | keep the temporary folder |

Send back `windows-acceptance-2-summary.txt` (and `windows-acceptance-2-report.json`).

### What it checks

1. **Add Interpreter** (everything through `environment_manager::Task`, the
   backend of the dialog's Create / Select / Reload buttons, and its
   `Registry` catalogue):
   Virtualenv › New with "install requirements" (an offline wheel generated by
   the helper) in a project folder whose name has a space and a non-ASCII
   letter; `Scripts\python.exe`, `pyvenv.cfg`, the installed package, `pip
   --version` and `pip show` checked by running the new environment's Python
   directly; Virtualenv › Existing; every discovered system Python selected
   as an existing interpreter (version compared with the interpreter's own
   answer); the `py` launcher as the base interpreter; "Inherit global
   site-packages"; refusal of an existing location; a missing base
   interpreter; Cancel while `python -m venv` runs (no process left); uv ›
   New when `uv` is on PATH; WSL with `-Distro`; naming, project
   association, project SDK, rename and "Remove from configured list" in an
   isolated catalogue (your own `%APPDATA%\rustpy` is checked to be untouched).
2. **Web Browsers and Preview**: Edge/Chrome/Firefox detection compared with
   App Paths (HKCU/HKLM) and the install folders; "Open in browser": the
   real preview host serves a page that each installed browser loads headless
   through RustPy's launch planner and launcher Run session (the page's JavaScript and
   stylesheet report back to a local listener); Stop ends the browser's
   process tree; Open URL passes an address with spaces and an option-like
   query as one argument; refused URLs; with `-Gui`, the real `rustpy.exe`
   opens the page in the WebView2 built-in preview
   (`--action WebPreview.Open`), the page reports back with an Edge WebView2
   user agent, and WebView2's data stays in RustPy's system folder.
3. **MSI**: when `wix` is installed, builds the MSI from `rustpy.wxs` and the
   shipped `rustpy.exe` with the `WixToolset.UI.wixext` extension (a global
   copy matching the WiX version, otherwise `wix extension add` into the
   temporary folder only), runs ICE validation (`wix msi validate`), inspects
   the package tables through Windows Installer (per-user, associations,
   shortcut, the `Core` / `FileAssociations` / `ContextMenu` / `AddToPath`
   features, their `ASSOCIATE_FILES` / `CONTEXT_MENU` / `ADD_TO_PATH`
   conditions, which feature owns each resource, the feature-tree dialog).
   It then installs it per user into the temporary folder with
   `ASSOCIATE_FILES=0 CONTEXT_MENU=0`, checks rustpy.exe, the Start menu
   shortcut, PATH and the feature states, that your `HKCU\Software\Classes`
   `.py`/`.pyi`/`.ipynb` keys (default values and all subkeys) are unchanged
   and that no RustPy ProgId or context-menu entry was added, uninstalls it
   and checks everything is removed and the `.py` keys are identical to
   before. A second, full install (associations and context menu on) runs
   only when no per-user `.py`/`.pyi`/`.ipynb` association exists; both are
   skipped (with the manual command printed) when a RustPy installation
   already exists. An aborted run uninstalls the test MSI. Without WiX it
   prints SKIP and the install command:

       dotnet tool install --global wix --version 5.0.2

   (needs the .NET SDK: `winget install Microsoft.DotNet.SDK.8`).

### Building the pack (Linux/WSL, cargo-xwin)

    qa/windows/assemble-pack-2.sh <output dir>

Never run the Windows executables from WSL; copy the folder to Windows.

## MSIX pack: Microsoft Store package

Files: `run-msix-acceptance.ps1`, `rustpy-<version>-windows-x64-test-signed.msix`,
`rustpy-msix-test.cer` (the throw-away self-signed certificate the package is
signed with; its subject is the manifest Publisher), `README.md`, `pack-info.txt`.

    powershell -ExecutionPolicy Bypass -File .\run-msix-acceptance.ps1
    powershell -ExecutionPolicy Bypass -File .\run-msix-acceptance.ps1 -Gui

| Option | Effect |
| --- | --- |
| `-Gui` | also open the real RustPy window through the package for a few seconds (screenshot, then it closes itself) |
| `-MachineCert` | trust the certificate in `LocalMachine\TrustedPeople` (elevated PowerShell) when Windows rejects it from `CurrentUser\TrustedPeople` with 0x800B0109 |
| `-KeepInstalled` | leave the package and the certificate installed for manual checks (the removal commands are printed) |
| `-Package <path>` | test another `.msix` |

Sideloading a package needs its signer to be trusted. The script imports the
test certificate into `CurrentUser\TrustedPeople` (never into a root store),
installs the package for the current user with `Add-AppxPackage`, checks
`Get-AppxPackage` (version, status, `WindowsApps` location), the manifest as
Windows registered it (`.py`/`.pyi`/`.ipynb` file type associations, the
`rustpy.exe` app execution alias, `runFullTrust`), that `Get-Command rustpy`
finds the alias in `%LOCALAPPDATA%\Microsoft\WindowsApps`, and runs
`rustpy --verbose --version` through the alias: it must print
`install: msix`, `package-identity: yes` and `updates: Microsoft Store`
(RustPy's own updater is off in Store installs). It then removes the package
and the certificate, checks the alias is gone and that the default values of
your `HKCU\Software\Classes\.py`/`.pyi`/`.ipynb` keys and the Explorer
`UserChoice` keys are identical to before (a package only offers RustPy in
"Open with" and Settings › Apps › Default apps). It refuses to run when a
package with the same identity name is already installed. Send back
`msix-acceptance-summary.txt` (and `msix-acceptance-report.json`).

### Building the pack (Linux/WSL)

    qa/windows/assemble-msix-pack.sh <output dir>          # x64; add arm64 for arm64

It cross-builds `rustpy.exe` with cargo-xwin, packs it with makemsix
(`packaging/windows/build-msix.sh --sign`; `BUILD_MAKEMSIX=1` builds makemsix
first) and signs a copy with osslsigncode. Never run the Windows executables
from WSL; copy the folder to Windows.
