# RustPy maintainer status

This page is for whoever picks up RustPy maintenance: what is finished, what is partial, what
still has to be verified for future releases, and the known open issues. Feature
detail lives in [roadmap.md](roadmap.md); user-facing issues are listed in
[docs/review-backlog.md](docs/review-backlog.md).

## Summary

- Version 1.0.0. [CHANGELOG.md](CHANGELOG.md) has a dated `1.0.0` section for the first public
  release. [RustPy v1.0.0](https://github.com/themuddfamily/rustpy/releases/tag/v1.0.0)
  is published with Windows x64 and ARM64 setup, MSI and portable packages plus checksums.
- Roadmap: 291 feature items, 288 done (`[x]`), 3 partial (`[~]`), none untouched.
  Remaining work covers macOS signing, the smaller screen-reader gaps listed below, and
  recorded corpus/oracle/fuzz runs.
- Linux is the primary development platform and the best-tested one. Windows 11 (x64) has been
  checked for interpreters, browsers and the web preview. Native x64 and ARM64 installer
  automation passed. macOS builds and automated tests pass on hosted Macs; the macOS items
  were accepted as done on that basis (2026-11-26) without hands-on testing on a Mac.

## Implemented features

Everything in the roadmap marked `[x]`: the editor, Python code insight (parser, type
inference, inspections, intentions, completion, navigation, refactorings, formatter), run and
debug, the test runners, coverage and profiler, Git and the other VCS integrations, the
terminal and Python Console, packages and interpreters, Jupyter notebooks and the scientific
viewers, the HTTP client, database tools, Docker, Kubernetes and remote interpreters,
deployment, frameworks (Django, Flask, FastAPI, Jinja2 and others), plugins, localisation, the
language server and the AI Assistant.

The published-release verification below records the current evidence and remaining gates.

## Partial

| Roadmap item | What is missing |
|---|---|
| §8 Cross-platform builds | Developer ID signing and notarisation on macOS; a Windows GUI run natively on ARM64 and of the Direct3D 12 path on a real machine |
| §8 Accessibility | Context menus are exposed as buttons; some Settings pages have unnamed sliders and fields; NVDA has not been observed reading a progress bar; nobody has listened to NVDA's speech, only read its log |
| §8 Quality | Recorded corpus, CPython oracle and fuzz runs with provisioned inputs remain outstanding |

## Published 1.0.0 verification

The published tag points to `6aa113f8b0042985955a7ca518f050d955f34910`.
All fourteen [CI jobs](https://github.com/themuddfamily/rustpy/actions/runs/40205175886)
passed on that revision: formatting, Clippy, builds, dependencies and test shards across
Linux, Windows and macOS. All 77 Python checks passed. The five type-check module tests
and a fresh isolated Linux headless startup smoke check also passed.

Both native [Windows packaging jobs](https://github.com/themuddfamily/rustpy/actions/runs/40205173038)
passed all 21 acceptance steps: portable CLI startup, silent Inno installation/reinstall/removal,
MSI core and full-feature installation, deleted-executable repair in a remembered custom
folder, integration checks and uninstall cleanup. Each executable is bound to recorded
linkage and retained runtime/source evidence. Independent review verified 4,021 evidence
files per architecture, the original linker records, all six download checksums and GitHub's
stored SHA-256 digests. The release includes `SHA256SUMS`.

Cancellation now stops both type-check syntax walks. The regression fails without the
checkpoints and passes with them; the unchanged local cancellation test measured 19.1 ms
p95 against 250 ms, and all three platform UI CI shards passed.

The local typing-frame gate passes on an otherwise idle host (2026-11-25, two cores):
the code/completion frame measured 34-41 ms p95 against the 60 ms bound in the test
profile, and 22-28 ms in a release build, where plain typing measured 10-12 ms p95.
The 83.5 ms figure recorded for 1.0.0 was taken while the shared host was under load.
These are headless frame timings.

The performance driver measured the release build in the GUI (2026-12-13, Linux, Xvfb with the
software renderer, ten cores, nine analysis workers). Every stage passed:

| Target | Limit | Measured |
|---|---|---|
| Cold start, process birth to first frame | < 2 s | 111-169 ms (12 runs) |
| Typing with highlighting, p95 | < 16 ms | 7.8-10.7 ms |
| Completion popup, p95 | < 100 ms | 11-25 ms |
| Superseded analysis stops, p95 | < 100 ms | 6.5-31 ms |
| 10k-file project | indexed in the background | 10,002 files, 343-619 frames drawn meanwhile, 470-550 MB |
| 100k-file project, peak memory | < 1 GB | 954-979 MB (four runs) |
| Million-line analysis | < 300 s | 30 s |

The 100k-file peak leaves 2-4 % of margin. It is reached while the index is rebuilt after
Invalidate Caches; one run peaked at 740 MB. Timings end at completed layout, not at
presentation, and no hardware GPU was measured.
Packages are unsigned. Interactive Windows GUI, accessibility, embedded-browser
acceptance and older-version upgrades remain unverified. Linux, macOS and Store installers
are not published for 1.0.0 or 1.0.1. Corpus, CPython oracle and fuzz gates still need recorded runs with their
provisioned inputs. Follow [docs/quality.md](docs/quality.md) and [docs/release.md](docs/release.md)
for subsequent releases.

## Continuous integration

`.github/workflows/ci.yml` runs fmt, Clippy, tests, the desktop build and cargo-deny on
Linux, Windows and macOS for every push to `main` and every pull request; all fourteen jobs
passed for the published 1.0.0 revision on 2026-10-25. Tests that depend on Unix tools or Unix
fixture paths are gated to the platforms that have them. The tests that were ignored on
Windows or macOS for behaviour not then understood were re-enabled in November 2026 with
their causes fixed; what remains open is in the known-issues list. CI also provisions fish,
a WSL distribution, pinned Pyramid and web2py installs and a trusted test CA so the
terminal-profile, framework and certificate checks run against the real thing.
`.github/workflows/release.yml` is dispatched by hand: its default builds and tests native
Windows x64 and ARM64 packages and the Linux x86_64 and aarch64 packages (`linux`, which can
be switched off). The Snap and the Flatpak (`sandbox_packages`), the macOS disk image
(`macos`) and publication are opt-in inputs. The Microsoft Store package (an unsigned
`.msixbundle` with the Partner Center identity) is kept as the `msixbundle` artifact of the
run; it is not a release asset.

A dry run of the release workflow on 2026-12-12
([Windows and Linux](https://github.com/themuddfamily/rustpy/actions/runs/48971473511),
[Snap](https://github.com/themuddfamily/rustpy/actions/runs/48971476247)) passed every job:
the Linux tar archive, `.deb` and `.rpm` for x86_64 and aarch64 were built with licence
evidence and checked by `scripts/test-linux-packages.sh` (archive layout, package metadata,
command-line start from each package, apt install and removal on Ubuntu 24.04, dnf install
and removal in a Fedora container); the Snap was built for both architectures, installed
on the runner without the host's unixODBC, started from the command line and removed; and
both Windows architectures passed their installation acceptance. No Linux GUI was opened
from a package. No Linux package or Snap has been published yet: the next release
includes the Linux packages unless it is dispatched with `linux=false`. The Snap is a workflow artifact
(a Snap Store release needs a store account and the classic-confinement review).

Dry runs on 2026-12-13 and 2026-12-14 added four more checks, all started from the command line only:

- [macOS](https://github.com/themuddfamily/rustpy/actions/runs/49104220563): a universal disk
  image built on Apple silicon and Intel runners. It carries OpenSSL 3.5.10 and unixODBC 2.3.14
  built from pinned upstream sources, with linkage and licence evidence from
  `scripts/prepare-macos-native-evidence.py`. `scripts/test-macos-package.sh` checked on both
  architectures that the image mounts, the signature verifies, every Mach-O file holds both
  architectures, nothing refers to Homebrew, and `--version` and `--help` run with Homebrew's
  OpenSSL and unixODBC moved aside. A release dispatched with `macos=true` includes it.
- [AppImage](https://github.com/themuddfamily/rustpy/actions/runs/49271245870) (2026-12-14):
  its runtime is built from the pinned sources in `packaging/linux/appimage` with Ubuntu's
  musl, and `scripts/prepare-appimage-runtime-evidence.py` supplies the runtime's evidence.
  The acceptance script ran `--version` and `--help` without FUSE, extracted the image and
  compared the runtime in front of it with the retained, evidence-covered file. It joins
  the Linux packages of a release.
- [Flatpak](https://github.com/themuddfamily/rustpy/actions/runs/49098176656): the executable
  linked on the Ubuntu runner with Ubuntu's unixODBC and libltdl, on the GNOME 49 runtime, for
  both architectures; installed, started, compared with its licence evidence and uninstalled.
  It is a workflow artifact, not a release asset.
- [Windows GUI and NVDA](https://github.com/themuddfamily/rustpy/actions/runs/49102475647):
  `qa/windows/run-nvda-acceptance.ps1` passed on the x64 runner (57 checks, 3 warnings) with
  NVDA 2026.3.2 and software OpenGL. Its experimental ARM64 job, which runs the x64 build
  under emulation, fails. `.github/workflows/windows-acceptance.yml` dispatches it; the owner
  can run `qa/windows/run-nvda-acceptance.bat` on a PC and send back the zip it writes.

The owner ran the script on 2026-12-14 on a Windows 11 Pro PC (x64, NVIDIA GeForce RTX 5070 Ti,
OpenGL 3.3, two 2560x1440 screens at 100 %) against the published 1.0.1 portable package:
55 checks passed, 2 failed and 3 warned. The GUI tour reached every step on the hardware
renderer, exited with code 0 and left no child process. NVDA read editor lines, completion,
the Project tree, Find Action, the Settings controls, a notification, the terminal and the
exit button. One failure was the unnamed text fields of 1.0.1, which are fixed on `main`;
the other was the startup check, which expected the wording NVDA uses when the script brings
the window forward, while here RustPy took the focus itself and NVDA read the title and the
caret line: the check now accepts both. The run also showed an unnamed focusable progress bar
in the status bar. The defects of that run and of the hosted runs are fixed on `main`.

The owner ran the script again on 2026-12-15 on the same PC against a build of `main` with
the five fixes: all 63 checks passed with no warning. The GUI tour ran on the hardware
renderer (OpenGL 3.3, NVIDIA). NVDA read the File menu and moved into it with Down, read the
exit question as a dialog with its message, and the dumps held no unnamed control or
focusable container; the Settings divider was a named splitter. No progress bar was on
screen during the run, and the Direct3D 12 path does not apply to that PC. The script could
not remove its work folder completely at the end.

That run also logged a 1.9 s UI freeze while typing in the Settings search field, which the
script did not report. After the performance work of 2026-12-15 (Settings search index built
in the background, search popups, start-up and idle background work, per-frame editor cost;
see the changelog) and script version 2, which fails on a freeze and reports timings, the
owner ran it again on that PC (Intel Core i9-14900, OpenGL): all 66 checks passed, no freeze,
input frames at most 12 ms (median 1-2 ms), and NVDA spoke a median 33 ms after a key press
(worst 251 ms). The slowest background tasks were framework discovery (about 0.5 s) and the
analysis of the 6-line file (about 0.27 s).

The slow spots found then have since been fixed on main (see the changelog): automatic
settings and workspace saves, document copies per keystroke, Git line markers, the three
start-up walks, the Python process per PEP 8 check, and the Terminal, console, completion
and spelling first-use stalls. The owner has not yet run the script on a build with them.
Known and not fixed:

- Import completion still parses every project file per request (2-5 s on 20,000 files).
- Saves the user triggers (settings dialogs, Ctrl+S, document auto-save) still write on the
  UI thread; stopping the Python Console can block for up to 0.5 s.
- A 750 ms frame while opening a very large project and 0.3-0.8 s completion frames with a
  library index were seen once each and not reproduced; a start-up frame of 100-190 ms on
  20,000 files remains unexplained.
- Framework discovery starts Python once per IDE start (about 0.5 s, in the background); its
  result is not kept on disk.
- Typing in a long file still does work per highlight span of the whole file.

## Known open issues and limitations

- **macOS**: the disk image is signed ad hoc, not with a Developer ID, and is not notarised,
  so Gatekeeper asks on first launch. It declares macOS 11 as its minimum but was tested on
  macOS 15 only; its GUI, a quarantined download and ODBC driver connections through the
  carried unixODBC are unchecked. The executables are shipped unstripped (about 155 MB per
  architecture) because the evidence binds them exactly as linked. No disk image has been
  published yet. See the macOS section of [packaging/README.md](packaging/README.md).
- **AppImage**: built and run from the command line without FUSE on Ubuntu 24.04 only. It
  bundles no libraries, so it needs glibc 2.39 and the host's GTK, WebKitGTK and unixODBC;
  its GUI, a FUSE-mounted start and other distributions are unchecked.
- **Flatpak**: not published. GNOME 49 may have reached its end of life; Flathub would need a
  build from source, which this bundle is not.
- **Windows GUI**: without an OpenGL 2 driver RustPy draws with Direct3D 12 (WARP when
  there is no GPU driver). This is checked on a hosted x64 runner without Mesa: the window
  opens, the GUI tour passes and the log names the renderer. In that run four NVDA speech
  checks fail that pass with software OpenGL on the same build (NVDA speaks late or misses a
  focus change; the cause is not established). With Direct3D 12 on the CPU and NVDA running, results depend on the machine: the
  same build gave a median key-to-speech time of 155 ms with every check passing on one
  hosted runner and 939 ms with four failed speech checks on another (2026-12-15), while
  RustPy's own input frames stayed at about 2 ms. With OpenGL the median was 78 ms. The
  acceptance script now records the processor. Unchecked: a real virtual machine or Remote
  Desktop session, native ARM64, the error shown when Direct3D 12 also fails, and the
  restart after an OpenGL failure that follows a passing start-up check, during which the
  first process waits without handling window messages. The diff and merge tools have no
  Direct3D fallback. The owner's PC ran the GUI tour of the current build on a real GPU
  with OpenGL.
- **Screen readers (Windows)**: the defects NVDA found are fixed and checked on a hosted
  runner and on the owner's PC: the menu bar is a menu bar whose menus Down enters, questions such as Exit RustPy
  are dialogs read with their message, resize handles are named splitters moved with the
  arrow keys, and progress bars are named and report a percentage. Still open: the Windows
  adapter of AccessKit does not report a menu's expanded state or an item's shortcut;
  context menus and popup menus outside the menu bar are still exposed as buttons; no
  progress bar was on screen in a hosted run, so NVDA has not been observed reading one;
  some Settings pages other than Accessibility still have unnamed sliders and fields; the
  new accessible names are in English only.
- **Snap**: built and install-tested on hosted runners (x86_64 and aarch64, command line
  only); not published to the Snap Store.
- **Microsoft Store**: the MSIX package is sideload-tested and carries the Partner Center
  identity; it has not been submitted, and the app has not been tried as an installed Store
  package (its settings folder, starting Python and the terminal inside the package).
- **Frameworks**: Pyramid, web2py, Mako and Chameleon are covered by automated tests only;
  Google App Engine deployment is not checked.
- **Notebooks**: Docker-hosted kernels are not a verified transport.
- **Databases**: MongoDB SRV connection strings, and SSH tunnels combined with non-direct
  proxies, are not supported.
- **Collaboration**: there is no hosted relay and no voice; sessions use direct, authenticated
  connections.
- **Rendering**: only software rendering (llvmpipe) has been measured; hardware GPU rendering
  has not been benchmarked.
- **Desktop integration**: real desktop-notification daemons and Wayland-specific behaviour
  have not been checked.

## Packaging placeholders to fill in

- The MSIX manifest carries the Partner Center product identity
  (`packaging/windows/msix/identity.env`); nothing has been submitted to the Store yet.
- Signing and notarisation credentials are not part of the repository.

## Where things are

- [README.md](README.md): overview, build instructions, crate map.
- [docs/architecture.md](docs/architecture.md): crate boundaries and data flow.
- [docs/contributing.md](docs/contributing.md): conventions, checks, pull requests.
- [docs/quality.md](docs/quality.md): every quality gate and how to run it.
- [docs/release.md](docs/release.md): release checklist.
- [packaging/README.md](packaging/README.md): installers and licence notices.
- [AGENTS.md](AGENTS.md): rules for automated contributors.
