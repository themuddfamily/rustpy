# Changelog

All notable changes to RustPy are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow
[Semantic Versioning](https://semver.org/). Early Access Program builds are tagged
`vX.Y.Z-eap.N` or `vX.Y.Z-beta.N` and published as GitHub pre-releases.

The section of a version becomes the notes of its GitHub release and the *What's New* page
that the IDE opens once after an update, so write the entries for users. When you release,
rename `[Unreleased]` to the new version and date, and start a new empty `[Unreleased]`
section above it (see [packaging/README.md](packaging/README.md#release-checklist)).

## [Unreleased]

## [1.1.0] - 2026-12-17

### Added

- **Linux packages:** releases now come with a tar archive, a `.deb`, an `.rpm` and an
  AppImage for x86_64 and aarch64. They are built on Ubuntu 24.04, so they need glibc 2.39 or newer, and
  they use the unixODBC runtime of the system (`libodbc2` on Debian and Ubuntu, `unixODBC`
  on Fedora), which the `.deb` and the `.rpm` install as a dependency.
- **macOS:** a universal disk image for Apple silicon and Intel can be published with a
  release. It needs nothing from Homebrew: OpenSSL and unixODBC are inside the application.
  It is not notarised, so macOS asks for confirmation the first time it is opened.

### Changed

- **Terminal:** the tool window has one compact header row: the title, a rounded chip per
  session showing its short name (the full command line is in its tooltip) with a close
  button, and + for a new session. Split, Find, Clear, Scroll to end, Float, Python Console
  and the profile choice moved into the ⚙ options menu at the end of that row. The command
  blocks list and the command line are hidden until switched on there (Show command blocks,
  Show command line), and the terminal text now sits on the tool window's own background
  with some padding around it.
- **Dialogs:** dialogs and confirmations have consistent, more comfortable spacing: wider
  margins around their content, a title bar that lines up with it, and room above and between
  the buttons. The spacing grows with the UI font size.

### Fixed

- **Windows:** `rustpy.exe` now displays the RustPy icon in File Explorer, including in the
  portable ZIP.
- **Debugger:** starting several debug sessions at once (a compound run configuration, or
  restarting more than one) could fail one of them with "Debug adapter port N is already owned
  by a session". Sessions now register only the port their debugger is really listening on.
  Two remote debug servers on the same port of different hosts can also be attached together.

- **Accessibility:** the keyboard focus outline of a scrolled editor no longer draws bright
  lines across the menu, toolbar, navigation bar and status bar; it outlines the visible part.
- **Project (Windows):** saving settings could, in the instant the settings file was being
  replaced, be mistaken for a change outside the configuration directory, which rescanned
  the project and could queue the settings files for upload to deployment servers.
- **Accessibility:** the main menu bar is exposed to screen readers as a menu bar of menus
  and menu items, named without their shortcut text. Down or Enter after Alt+F moves into
  the open menu, the arrow keys move between items and menus, and Escape returns to the
  menu title and then to the editor.
- **Performance:** typing in the Settings search field no longer freezes the IDE for
  seconds; the option names are indexed in the background when Settings opens.
- **Performance:** switching back to the window, or closing Settings and other dialogs, no
  longer re-analyses the open editors or walks the project when the file watcher covers it.
  Saving the workspace and writing bytecode or Git files no longer rebuild the file list,
  the symbol index or the gutter markers.
- **Performance:** Git status is read in the background when files or the repository change,
  instead of on the UI thread every two seconds. Local History records edits in the
  background after a pause in typing instead of on every keystroke, and cleans up hourly.
- **Performance:** framework support no longer starts the interpreter on every analysis:
  installed packages are listed once until they change, the web-framework check runs only
  for files that use FastAPI, Flask or SQLAlchemy, and pytest fixtures are listed again only
  when a test or `conftest.py` file changes.
- **Performance:** Search Everywhere, Find Action and Go to File / Class / Symbol open
  without listing the project's files on the UI thread, so opening them no longer takes
  longer in larger projects, and typing in them does less work per keystroke. Go to Symbol
  and Go to Class no longer freeze the IDE before the project is indexed: the fallback scan
  runs in the background.
- **Quality:** the Windows acceptance script (version 2) reports timings and fails on a UI
  freeze, keeps only RustPy's and NVDA's speech and keys in what it collects (other
  programs and Windows notifications are removed), and releases its work folder before
  deleting it. The performance driver has a `dialogs` stage for Settings search, Search
  Everywhere, Go to File, Find Action and the menus.
- **Performance:** an idle IDE no longer redraws every 50 ms for 300 ms after each caret
  move or keystroke, and an open Terminal no longer redraws the window every 60 ms; only
  the focused terminal's cursor blinks.
- **Performance:** in long files the editor no longer copies the document text, its
  highlight spans or its fold regions on every frame; idle frames of a 10,000-line file
  make about 3,500 allocations instead of about 18,000. The menu snapshot is republished
  only when it changes.
- **Quality:** the debug log records frame timing for 1.5 s after each key press, to
  diagnose late screen reader speech.
- **Performance:** the periodic 30-second save no longer freezes the window on a slow disk:
  the workspace (`.rustpy/workspace.json`) and `settings.json` are written by background
  writers. Newer saves replace older queued ones, and switching or closing a project and
  quitting wait for them first, so nothing is lost on a normal quit.
- **Performance:** re-analysing a file after an edit no longer starts Python for the full
  PEP 8 check: one pycodestyle process per interpreter stays running, which brings
  re-analysis of a small file from 100-300 ms down to a few milliseconds. The debug log
  shows where each analysis run spent its time.
- **Performance:** the editor's Git change markers are computed in the background after a
  pause in typing, with the HEAD text cached until Git reports a change; typing no longer
  reads the repository or diffs the file on the UI thread.
- **Performance:** typing in a long file no longer copies the whole document several times
  per keystroke: reparsing, highlighting, analysis, run markers, TODO highlights and Local
  History share one read-only snapshot of each version of the text (about 6 MB less
  allocated per keystroke in a 240 KB file). The editor's row layout is reused between
  frames instead of being rebuilt.
- **Performance:** opening a project walks its folders once and parses each Python file at
  most once; the separate "Indexing" pass is gone and "Add import" fixes take their names
  from the symbol index. Import completion, Find Usages, the TODO scan and Search Everywhere
  use the project's file list instead of walking the project, and honour excluded folders.
- **Performance:** a replaced analysis database is freed in the background instead of in a
  UI frame, the gutter's navigation markers no longer start work for each step of opening
  a project, and Django metadata is computed again only when the files its set-up loaded
  change.
- **Performance:** opening the Terminal or the Python Console no longer starts its process
  in the frame: the tab appears at once as "Starting…", text typed meanwhile is sent once
  the shell or interpreter is ready, and a failed start shows its error in the tab. The
  console redraws when output arrives instead of every 60 ms.
- **Performance:** the first code-completion popup and the first key press after opening a
  file no longer pause while completion and the spelling dictionary initialise; both are
  prepared in the background. Search Everywhere no longer reparses unchanged unsaved
  editors each time it opens.
- **Windows:** the main thread has the 8 MB stack it has on Linux and macOS. With Windows'
  default of 1 MB, a development build overflowed its stack while starting and closed
  before its window opened.
- **Windows:** RustPy now starts on machines without an OpenGL 2 driver (virtual machines,
  Remote Desktop, the Microsoft Basic Display Adapter) by drawing with Direct3D 12, using
  WARP when there is no GPU driver; if no renderer works it explains which driver is missing
  instead of showing no window. "Use software rendering" now works on Windows, and the log
  names the renderer in use.
- **Accessibility:** panel resize handles (Settings page list, tool windows, editor splits,
  diff and merge panes, dialogs) are named splitters that the arrow keys move, instead of
  empty "custom" Tab stops. Toolbars, the status bar and button rows no longer have a resize
  handle, and the Problems speed search field has a name.
- **Accessibility:** progress bars and spinners (indexing and background tasks in the
  status bar, the Background Tasks popup, dialogs, Shared Indexes, notebook progress widgets
  and test runs) are named after their task and report their percentage. The status bar's
  indexing bar is no longer an unnamed Tab stop; a named button opens its settings.
- **Accessibility:** the Exit RustPy question and the other modal questions are exposed to
  screen readers as dialogs named by their title and described by their message; only the
  focused button was read before.
- **Accessibility:** screen readers now announce the Settings search, Go to Line, Search
  Everywhere, search scope and terminal command fields and the navigation bar by name; they
  were announced as an unnamed edit field.
- **Security:** updated `serde_json` to 1.0.157, which fixes three advisories in its JSON
  parsing (RUSTSEC-2026-0649, RUSTSEC-2026-0650 and RUSTSEC-2026-0659), and replaced the
  yanked `serde` 1.0.229 and `pin-project-lite` 0.2.17 releases.

## [1.0.1] - 2026-11-27

### Changed

- **Downloads:** the Windows portable ZIP, setup program and MSI are about 90% smaller
  (about 35–55 MB each instead of about 420 MB). They no longer contain `Native-Licenses.zip`;
  they keep `LICENSE` and `THIRD-PARTY-NOTICES.txt`, which now also include the Rust
  standard library, compiler-rt and WebView2 SDK licences. The corresponding source and
  licence evidence for each build is published once per architecture beside the packages, as
  the release asset `rustpy-<version>-windows-<arch>-native-licenses.zip`.

- **Build:** the UI foundation (theme, fonts, localization, accessibility, actions and
  keymaps) and the tool window panels that need no application state (terminal, services,
  deployment, coverage, profiler, previews, Database and diagrams, …) moved out of the large
  `rustpy-ui` crate into `rustpy-ui-base`, `rustpy-ui-panels` and `rustpy-ui-db`, which compile
  in parallel and are not rebuilt by edits in `rustpy-ui`. The IDE behaves exactly as before.

### Fixed

- **TODO:** the Scope-based tab now shows results that finish scanning before the project file list is ready.
- **File watching:** paths keep their canonical spelling if a temporary file is renamed while the watcher is classifying it. This prevents settings saves via a directory alias from being mistaken for project changes.

- **Interpreters (Windows):** process launching in the IDE (Git, terminals, scripts,
  interpreter checks) could freeze for good while interpreter discovery started the
  Microsoft Store `python.exe` alias. Discovery now reads Store aliases without running
  them: when Python is not installed from the Store the alias (which would only open the
  Store) is not listed, and choosing it reports "not installed"; a Store Python is checked
  through its installed program. Interpreter checks that cannot even start now give up at
  their time limit without holding up other programs.

- **Command-line launcher:** on a loaded machine `rustpy <file>` could be refused with
  "Busy: another window holds application admission" although no other window was busy,
  and a window that had just switched projects could stay unregistered (so `rustpy <file>`
  did not reach it) until the next repaint. A window now waits only for a lock that a Quit
  of all windows actually holds, not for the time it takes to read the window state, and a
  window whose registration is still pending keeps retrying even while it is idle.
- **Command-line inspection:** `rustpy inspect` could run for hours on ordinary code. Type
  inference was exponential in a row of `if` statements that test and rebind one variable
  and in a method chain on an unresolved name (`query.filter(a).filter(b)…`), rescanned
  the whole file for every narrowing condition, and the command re-read every file from
  disk on each access. Ninety standard-library modules now take about 20 seconds and the
  RustPy checkout (5,700 files) about 12 seconds on eight cores. The command prints each
  file as it starts (`[12/90] Inspecting path`) and names files that take ten seconds or
  more; `-v0` stays quiet. Folders tagged with `CACHEDIR.TAG` (Cargo target directories
  under any name) are no longer project files. The IDE's inspections benefit as well.
- **Build:** removed unused workspace dependencies and inherited the repository URL in
  the application package, clearing Cargo's three workspace manifest warnings.
- **Code completion:** when type inference took longer than the lookup's time budget, smart
  completion (Ctrl+Shift+Space) left out its expected-type suggestions such as `Point()` or
  `Color.RED`. The lookup now opens with what was found and fills in the rest when inference
  finishes, keeping the selected item.
- **Terminal (Windows):** WSL profiles now start the configured distribution and shell;
  before, `wsl.exe` did not recognise its options and ran the whole command line in the
  default distribution's shell.
- **Certificates (macOS):** CAs trusted as roots in the keychain trust settings without a
  policy restriction (as `security add-trusted-cert -r trustRoot` records them) are now used
  for HTTPS connections.
- **Project:** saving settings (in this or another RustPy window) no longer counts as a
  project change: the project is no longer rescanned, the IDE no longer keeps waking up, and
  the settings files are no longer queued for upload to deployment servers.
- **Debugger (Windows):** stopping a debug session whose adapter is idle now closes the
  adapter connection at once instead of waiting until the adapter disconnects.
- **Run:** a running process's PID (used by attach actions and the Run console) no longer
  briefly disappears while the IDE checks whether the process is still alive.
- **Run:** a program run in the terminal emulator that is killed by a signal is now reported
  as terminated, naming the signal, instead of "exit code 1".
- **Run and Terminal (Linux, macOS):** a program that cannot be started in the terminal
  emulator is now reported with the reason it could not start, instead of finishing with
  "exit code 1" and no explanation.
- **Windows:** inspecting compiled extension modules (generated stubs and documentation)
  no longer occasionally fails with an empty result when the inspection finishes quickly.
- **Windows:** closing a project, or opening and closing editors outside it, can no longer
  freeze the IDE when a folder is created or deleted at the same moment; the file watcher
  stopped by the change could take over that folder's handle and block it forever.
- **Terminal (Windows):** a terminal tab whose shell exits or is stopped now finishes instead
  of staying open with its output reader still waiting.
- **Terminal:** PowerShell (pwsh) on Linux and macOS no longer garbles the first command;
  the terminal now answers cursor-position and status queries.
- **Terminal (Windows):** shell integration (prompt marks, working directory) now works in
  Windows PowerShell 5.1 profiles.
- **web2py:** projects created by the New Project wizard now serve their own application
  instead of redirecting to web2py's welcome application.
- **Web preview (Windows):** the built-in preview server no longer resets connections, so
  pages and assets load reliably instead of failing with a connection reset.
- **Windows:** project workspaces, window sessions and the window registry are saved even
  while another RustPy window is reading them, instead of failing with "access denied".
- **Windows:** `rustpy --wait` returns normally when the window it waits for is closed by
  ending its process, instead of reporting a connection error.
- **Backups before save:** a backup folder that cannot be created is reported as a backup
  failure; on Windows it was mistaken for an external change and blocked later saves.
- **Freeze notice:** the "UI Freeze" notice no longer takes the keyboard from the editor or
  tool window you are working in: the caret keeps blinking and Tab keeps moving through the
  IDE while it is shown.
- **Terminal sessions:** opening a project without terminals no longer rewrites
  `settings.json` two seconds later to record an empty session, which also pushed the saved
  terminal sessions of other projects out of the list.
- **Git log:** keyboard focus in the log toolbar is no longer lost when a log search or
  indexing run finishes in the background.
- **Directory comparison (macOS, Windows):** comparing two folders now works on macOS and
  Windows instead of always reporting an incomplete result; links and junctions are listed
  but never followed.
- **rsync deployment (macOS):** works with the rsync 2.6.9 and openrsync that ship with macOS
  (no Homebrew rsync needed), and remote listings work on servers with BSD `find`, such as macOS.

## [1.0.0] - 2026-10-25

First public release. RustPy is new, so this section lists what the IDE can do rather
than changes against an earlier version. Linux is the best-tested platform. CI builds and
automated tests pass on Linux, Windows and macOS; native GUI and installer acceptance checks
remain incomplete.

### Added

- **Editor:** multiple carets and block selection, smart keys, folding, soft wrap, sticky
  lines, inlay hints, rainbow brackets, semantic highlighting, live, postfix and surround
  templates, macros, local history, scratch files, bookmarks, editor splits and floating
  editors, Markdown preview, image, hex and large-file viewers, EditorConfig support.
- **Python code insight** on RustPy's own lossless parser and type inference with bundled
  typeshed stubs: completion (basic, smart, auto-import), parameter info, quick documentation,
  about 60 inspections with quick fixes, intentions, spelling and grammar checks, regex
  injection, run-time type collection and a Black-compatible formatter.
- **Navigation and refactoring:** Search Everywhere, go to class, file, symbol and action, find
  usages, structural search and replace, type, method and call hierarchies, rename, extract,
  inline, change signature, move, pull up and push down, safe delete.
- **Run, debug and test:** run configurations, a debugpy-based debugger, pytest, unittest,
  doctest, behave and Twisted Trial runners, branch coverage, a profiler, a concurrency diagram,
  and a Python Console with variables, a DataFrame viewer and `# %%` cells.
- **Version control:** Git (commit, diff, log graph, branches, merge, rebase, stash, blame,
  conflicts, GitHub pull requests), plus Mercurial, Subversion and Perforce support.
- **Tools:** embedded terminal, Python Packages (pip or uv) with PyPI and OSV vulnerability
  checks, interpreter discovery and creation (virtualenv, conda, Poetry, Pipenv, uv, Hatch,
  PDM, SSH, Docker, WSL), HTTP client, database tools, Docker and Kubernetes, deployment over
  SFTP, rsync and FTP, tasks and contexts, an interactive features trainer.
- **Frameworks and data science:** Django, Flask and FastAPI support with endpoints and
  templates (Jinja2, Django), a Jupyter notebook editor, scientific table and plot viewers,
  Gherkin `.feature` files.
- **Language server:** `rustpy lsp` serves inspections, completion, navigation, rename and
  formatting to other editors.
- **AI Assistant:** chat with editor context, AI actions and commit-message generation through
  the Anthropic Messages API or a compatible Chat Completions provider.
- **Customisation:** Dark, Light and High Contrast colour schemes and UI themes, keymap presets,
  declarative plugins, settings sync, a UI in English and eight other languages, accessibility
  support through AccessKit.
- **Help › Check for Updates…** looks for a newer release on GitHub and shows its release
  notes, with **Download**, **Ignore This Update** and **Remind Me Later**.
- **Settings › Appearance & Behavior › System Settings › Updates**: check for updates on
  startup (at most once a day) on the *Stable Releases* or *Early Access Program* channel,
  the time of the last check, and the repository that releases come from.
- **Help › What's New in RustPy** shows the changes of the running version; it opens by
  itself once after RustPy is updated.
- Linux packages: `.rpm`, a Flatpak manifest, a Snap (classic confinement) and AppStream
  metadata for software centers; packages for 64-bit Arm (aarch64). *Open With* in file
  managers offers RustPy for Python files and Jupyter notebooks.
- Windows: builds for Windows on Arm (arm64). The installer can associate `.py`, `.pyw`,
  `.pyi` and `.ipynb` files with RustPy, add *Edit with RustPy* and *Open Folder as RustPy
  Project* to the Explorer context menu and add RustPy to `PATH`; the uninstaller removes
  all of it again. Packages include native-library licences and source material, and link
  the compiler runtime statically so no separate Visual C++ runtime installation is needed.
- macOS: one universal app for Apple silicon and Intel Macs. Finder's *Open With* lists
  RustPy for `.py`, `.pyi` and `.ipynb` files, and the app bundle contains a `rustpy`
  command-line launcher.

### Fixed

- Type checking stops obsolete analysis promptly after an edit instead of continuing
  through the remaining syntax and annotation checks.
- Windows MSI repair restores the remembered installation directory before resolving
  the locations of installed files.
