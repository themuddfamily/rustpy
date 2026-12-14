# Packaging and distribution

How to turn the workspace into installable release artifacts (roadmap §8, "Cross-platform
builds"). Every artifact takes its version from `[workspace.package] version` in the root
`Cargo.toml`, so bump it there before tagging a release. Where the IDE keeps settings, logs
and per-project files is described in
[docs/configuration-directories.md](../docs/configuration-directories.md).

| Platform | Artifact | Built by |
|---|---|---|
| Linux (most distributions) | `RustPy-<version>-<arch>.AppImage` | `packaging/linux/build-appimage.sh` |
| Debian, Ubuntu | `rustpy_<version>-1_<arch>.deb` | `packaging/linux/build-deb.sh` (cargo-deb) |
| Linux, from a checkout | `~/.local/bin/rustpy`, desktop entry and icon | `scripts/install.sh` |
| Windows | `rustpy-<version>-windows-<arch>-setup.exe`, `…-portable.zip` | `packaging/windows/build.ps1` (Inno Setup) |
| Windows, cross-built on Linux/WSL | `rustpy-windows-x86_64.zip` | `scripts/build-windows.sh` ([WINDOWS.md](../WINDOWS.md)) |
| macOS | `RustPy.app`, `RustPy-<version>-<arch>.dmg` | `packaging/macos/build-app.sh` |
| Fedora, RHEL, openSUSE | `rustpy-<version>-1.<arch>.rpm` | `packaging/linux/build-rpm.sh` (cargo-generate-rpm) |
| Linux | `rustpy-<version>-linux-<arch>.tar.gz` (the updater's archive layout) | `packaging/linux/build-tar.sh` |
| Linux sandboxes | Flatpak bundle, classic Snap | `packaging/linux/flatpak/build-flatpak.sh`, `packaging/linux/build-snap.sh` |
| Windows | `rustpy-<version>-windows-<arch>.msi` | `packaging/windows/build-msi.ps1` (WiX v4/v5) |
| Windows, Microsoft Store | `rustpy-<version>-windows-<arch>.msix`, `rustpy-<version>-windows.msixbundle` | `packaging/windows/build-msix.sh` (makemsix, Linux/WSL) or `build-msix.ps1` (makeappx, Windows) |
| Linux, macOS, Windows | all of the above, per architecture | `.github/workflows/release.yml` (manual dispatch; publishing is an opt-in input) |

```
packaging/
├── README.md               this file
├── linux/
│   ├── rustpy.desktop      desktop entry (Exec=rustpy %f, Icon=rustpy, StartupWMClass=rustpy)
│   ├── rustpy.svg          the logo, a snake-like S in a rounded square; source of every icon
│   ├── build-appimage.sh   AppDir + appimagetool
│   └── build-deb.sh        cargo-deb wrapper; the package metadata is in crates/rustpy/Cargo.toml
├── windows/
│   ├── rustpy.iss          Inno Setup script
│   ├── build.ps1           release build, icon, portable zip and installer
│   ├── rustpy.wxs          WiX v4/v5 MSI source (per user, feature tree)
│   ├── build-msi.ps1       MSI build (needs WiX and WixToolset.UI.wixext)
│   ├── msix/               MSIX manifest template, identity placeholders, logos (Assets/)
│   ├── build-msix.sh       MSIX from cross-built exes with makemsix; test signing with osslsigncode
│   └── build-msix.ps1      MSIX and .msixbundle with makeappx; test signing with signtool
└── macos/
    └── build-app.sh        RustPy.app (Info.plist, icon), signing, .dmg, notarization
scripts/install.sh          per-user install from source (Linux)
```

Every script prints its usage with `--help` (`Get-Help packaging\windows\build.ps1` on Windows).

## What the binary needs at run time

`rustpy` links unixODBC (`libodbc.so.2`) as well as its C/runtime libraries.
Other linked dependencies depend on the enabled features; inspect the candidate
binary's dynamic dependencies before packaging. It needs a glibc at least as new
as the build machine's (2.39 when built on Ubuntu 24.04), so build Linux packages on
the oldest distribution you want to support. The windowing libraries are
opened at run time by winit and glutin: `libxkbcommon.so.0`; on X11 `libxkbcommon-x11.so.0`,
`libX11`, `libX11-xcb`, `libxcb`, `libXcursor`, `libXi` and `libXrender`; on Wayland
`libwayland-client` and `libwayland-egl`; and `libEGL` or `libGL`. Desktop systems have them
all. Python, Git and the other tools the IDE drives are found at run time, never bundled.

The release profile keeps line-level debug info (`debug = 1`), so the scripts strip the
packaged binary (about 850 MB before, about 180 MB after `--strip-debug`; the compressed
packages are 35 to 60 MB): `strip --strip-debug` for the
AppImage and `install.sh`, which keeps symbol names for backtraces, and cargo-deb's
`--strip-unneeded` for the `.deb`. Pass `--no-strip` to keep everything.

## Linux

You need a Rust toolchain at least as new as `rust-version` in `Cargo.toml`, the development
headers (`libxkbcommon-dev libwayland-dev libgtk-3-dev unixodbc-dev`), `dpkg-dev` for the
`.deb`, and network access for the AppImage (its runtime sources and appimagetool are
downloaded and verified against pinned SHA256 values).

The mandatory database backend links unixODBC independently of
`native-web-preview`. On Debian/Ubuntu, `unixodbc-dev` supplies the build-time
headers and unversioned `libodbc.so` linker library; prebuilt executables require
`libodbc2`, which supplies `libodbc.so.2`. The runtime package alone cannot fix
`cannot find -lodbc`. On RPM-based systems the corresponding development package
is `unixODBC-devel`, and the installed runtime must provide `libodbc.so.2`.
Database-specific ODBC drivers are not included by installing the driver manager.

AppImage, tar archives and checkout/user-prefix installs do not bundle unixODBC;
install the host runtime before launching them (Debian/Ubuntu: `libodbc2`). The
Snap recipe explicitly builds against `unixodbc-dev` and stages `libodbc2`.
The GNOME runtime does not ship unixODBC, so the Flatpak carries the same Ubuntu
`libodbc.so.2` and `libltdl.so.7` files as the Snap in `/app/lib/<multiarch>`; the host's
`/etc/odbcinst.ini` and drivers are not visible in the sandbox (set `ODBCSYSINI`/`ODBCINI`
with `flatpak override --user --env=` to use your own configuration).

### AppImage

```sh
packaging/linux/build-appimage.sh              # cargo build --locked --release -p rustpy, then package
packaging/linux/build-appimage.sh --no-build   # package the existing target/release/rustpy
packaging/linux/build-appimage.sh --out dist   # write to dist/ instead of target/appimage/
```

The script assembles `RustPy.AppDir`: `AppRun`, `usr/bin/rustpy`, the desktop file and the icon
(in the AppDir root and under `usr/share`), `.DirIcon` and the AppImage runtime. The runtime,
the static executable at the front of every AppImage, is built from source by
`packaging/linux/appimage/build-runtime.sh` (once, into `<target dir>/appimage-runtime/<arch>`):
AppImage/type2-runtime at a release commit and the libraries it links statically (libfuse
with upstream's patch, squashfuse, zstd, zlib and mimalloc), all pinned with their SHA256 in
`packaging/linux/appimage/runtime-sources.json`, linked against Ubuntu's musl
(`musl-tools meson ninja-build cmake autoconf automake libtool`). The build records the
linker trace, and `scripts/prepare-appimage-runtime-evidence.py` attributes every linked
object to a pinned source or to the exact Ubuntu musl and GCC packages; that evidence joins
the AppImage's licence bundle. Upstream's prebuilt runtimes are not used: they link Alpine's
packaged libraries, whose exact versions their releases do not record. appimagetool is the
release pinned in the same file, downloaded once into `<target dir>/appimagetool` and checked
by SHA256 (`APPIMAGETOOL` overrides it). It gets the runtime with `--runtime-file` (no implicit
download), and the same file stays at `usr/lib/rustpy/appimage-runtime`, where the licence
gate requires the runtime manifest to cover it. For another architecture's `--target`, set
`APPIMAGETOOL_RUNTIME_FILE` and `APPIMAGETOOL_RUNTIME_EVIDENCE` to a runtime built on that
architecture. The result is `RustPy-<version>-<arch>.AppImage`, about 55 MB, with
`RustPy-<version>-<arch>-AppImage-native-licenses.zip` beside it. Because appimagetool runs
with `APPIMAGE_EXTRACT_AND_RUN=1`, it works in containers and CI without FUSE. Users run the
file directly after `chmod +x`. No libraries are bundled (see above).

### Debian and Ubuntu package

```sh
packaging/linux/build-deb.sh                   # installs cargo-deb if missing, builds, packages
packaging/linux/build-deb.sh --no-build        # package the existing target/release/rustpy
packaging/linux/build-deb.sh --target aarch64-unknown-linux-gnu
sudo apt install ./target/debian/rustpy_0.1.0-1_amd64.deb
```

`build-deb.sh` runs `cargo deb -p rustpy --locked --strip` with any arguments you add, which
can be cargo-deb's own options such as `--deb-revision`, `--dbgsym` or `-o`. Passing
`--no-strip`, `--separate-debug-symbols` or `--dbgsym` replaces the default `--strip`. The
script then prints the control fields and the file list. The `[package.metadata.deb]` section
of `crates/rustpy/Cargo.toml` defines the package:

- files: `/usr/bin/rustpy`, `/usr/share/applications/rustpy.desktop` and
  `/usr/share/icons/hicolor/scalable/apps/rustpy.svg`, plus the generated
  `/usr/share/doc/rustpy/copyright`;
- `Depends: $auto, libgtk-3-0 | libxkbcommon0, libodbc2`; `dpkg-shlibdeps`
  derives linked-library requirements such as `libc6`, `zlib1g` and unixODBC.
  The explicit ODBC runtime dependency must remain even when automatic discovery
  is unavailable; development headers belong on the build machine;
- `Recommends: python3, libxkbcommon-x11-0, libegl1 | libgl1`;
- section `devel`, maintainer `RustPy maintainers <contact@adammudd.co.uk>`.

### Release builds and licence evidence

Every package must pass the licence gate (see [Bundled resource notices](#bundled-resource-notices)),
which needs a linkage manifest for the exact executable in the package. For release
packages, build the executable with

```sh
scripts/build-linux-release.sh [x86_64-unknown-linux-gnu | aarch64-unknown-linux-gnu]
```

on Ubuntu, then run `build-tar.sh`, `build-deb.sh` and `build-rpm.sh` with `--no-build`
(`RUSTPY_NO_BUILD=1` for `build-tar.sh`) and the same target. The script links through
`scripts/record-native-link.py` and keeps the linker map, trace and link record in
`<target dir>/linux-evidence/<target>`. Each recipe then calls
`scripts/prepare-linux-native-evidence.py` for the binary it staged
(`packaging/linux/native-evidence.sh`): it attributes every linked object to the Rust
toolchain, a locked crate or an Ubuntu package, downloads the exact Ubuntu source packages
of the glibc and GCC start-up code from Launchpad and the Rust source component, and
writes the manifest. An executable built with plain `cargo build` has no link evidence, so
the recipes stop at the licence gate unless you export a reviewed
`RUSTPY_NATIVE_RUNTIME_MANIFEST` yourself.

The notices carry the Ubuntu copyright files of that start-up code
(`packaging/NOTICE-linux-system-runtime.txt`) and of the libraries the Snap carries
(`packaging/NOTICE-snap-bundled-libraries.txt`). Regenerate them on the release build
system when its glibc, GCC or unixODBC packages change their copyright files:

```sh
python3 scripts/prepare-linux-native-evidence.py --system-notice packaging/NOTICE-linux-system-runtime.txt
python3 scripts/prepare-linux-native-evidence.py --package-notice packaging/NOTICE-snap-bundled-libraries.txt \
    --package libodbc2 --package libltdl7
python3 packaging/update-notices.py
```

`scripts/test-linux-packages.sh <directory>` checks a build's tar archive, `.deb`, `.rpm` and
AppImage: layout, metadata and command-line start from each, installing and removing the
`.deb` with apt, and, with `RUSTPY_RPM_TEST_IMAGE`, installing the `.rpm` with dnf in a
container. The AppImage is started with `--appimage-extract-and-run` (no FUSE needed) and
extracted, and its runtime is compared with the retained, evidence-covered runtime file. It
installs system-wide, so it is for disposable machines such as CI runners only.

The Snap recipe does the same inside snapcraft: it links with a library search path for the
unixODBC library it stages, and the evidence producer accepts that library (and libltdl)
as byte-identical copies of the build host's Ubuntu package files, with their exact source
packages. The Flatpak is built the same way: `packaging/linux/flatpak/build-flatpak.sh`
links the executable on the Ubuntu 24.04 host (not in the GNOME SDK) with a run path to
`/app/lib/<multiarch>`, where it puts the host's unixODBC files, and the manifest only
copies that tree into `/app` without stripping it, on the GNOME runtime (glibc newer than
2.39, WebKitGTK 4.1). The producer then covers the finished `/app` tree as it covers the
Snap; the runtime is not part of the bundle. The AppImage's runtime
brings its own evidence (see the AppImage section), merged with `--bundled-evidence`.

### Install for the current user from a checkout

```sh
scripts/install.sh                     # cargo build --locked --release -p rustpy, install into ~/.local
scripts/install.sh --prefix /opt/rustpy --no-build
scripts/install.sh --uninstall
```

The script installs three files:

- `<prefix>/bin/rustpy`, with debug info stripped unless you pass `--no-strip`;
- `<prefix>/share/icons/hicolor/scalable/apps/rustpy.svg`;
- `<prefix>/share/applications/rustpy.desktop`, with `Exec` and `TryExec` rewritten to the
  installed binary (quoted per the Desktop Entry spec when the path needs it). The menu entry
  therefore works even when `<prefix>/bin` is not on the desktop session's `PATH`.

It then runs `update-desktop-database` and refreshes an existing GTK icon cache when those
tools are present. If `<prefix>/bin` is missing from `PATH`, it tells you to add it.
`--uninstall` removes the three files and keeps your settings.

The desktop entry registers RustPy for `text/x-python` and `text/x-python3`, so it appears in
*Open With* for `.py` files. It does not register folders, so it can never become the default
file manager; open a folder with `rustpy <dir>`.

## Windows

You need Rust with the MSVC toolchain (Visual Studio Build Tools) and
[Inno Setup 6.3 or newer](https://jrsoftware.org/isdl.php) for the installer. ImageMagick
(`magick`) is optional; with it, the installer gets an icon.

```powershell
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -NoBuild -SkipInstaller
powershell -ExecutionPolicy Bypass -File packaging\windows\build.ps1 -Target aarch64-pc-windows-msvc
```

`build.ps1` builds `rustpy.exe` and renders `rustpy.ico` from the SVG when ImageMagick is
installed. It then writes `target\windows\rustpy-<version>-windows-<arch>-portable.zip`, which
holds `rustpy.exe`, a `README.txt` and `rustpy-portable.cmd`. That launcher points
`RUSTPY_CONFIG_DIR` at a `config` folder next to the executable. Finally, if it finds
`ISCC.exe` (`$env:ISCC`, an `Inno Setup 6` folder under Program Files or
`%LOCALAPPDATA%\Programs`, or `PATH`), it compiles `rustpy.iss` into
`target\windows\rustpy-<version>-windows-<arch>-setup.exe`.

The installer (`rustpy.iss`):

- installs per user into `%LOCALAPPDATA%\Programs\RustPy` without administrator rights. An
  administrator can choose to install for all users (Program Files and HKLM) instead;
- creates the Start Menu shortcut and registers `rustpy.exe` under *App Paths*, so Win+R
  `rustpy` works;
- offers these tasks, all unchecked by default:
  - a desktop shortcut;
  - adding the installation folder to the user's (or, for all users, the system) `PATH`;
  - file associations for `.py`, `.pyw`, `.pyi` and `.ipynb`, each a `RustPy.<ext>` ProgID
    under `<ext>\OpenWithProgids` and `Applications\rustpy.exe\SupportedTypes`. RustPy then
    appears in *Open with* and in *Default apps*, and the current default handler (usually
    the Python launcher) stays the default;
  - Explorer context menu entries: *Open Folder as RustPy Project* on folders and folder
    backgrounds, *Edit with RustPy* on files;
- installs x64 builds on Windows on Arm as well (`x64compatible`). `-Target aarch64-…`
  produces a native arm64 installer;
- removes everything it registered on uninstall, and leaves the settings in
  `%APPDATA%\rustpy` alone.

To override the defaults, run `ISCC.exe` by hand with `/DMyAppVersion=…`, `/DBinDir=…`,
`/DOutDir=…`, `/DArch=x86_64|arm64` and `/DIconFile=…`. A `packaging\windows\rustpy.ico` next to
the script is used automatically. You can also cross-build a portable zip of the Windows
binary from Linux or WSL with `scripts/build-windows.sh` (see [WINDOWS.md](../WINDOWS.md)).

### MSI (WiX)

`build-msi.ps1 -Target x86_64-pc-windows-msvc` (or `aarch64-…`; `-NoBuild` reuses the
release binary) builds `target\windows\rustpy-<version>-windows-<arch>.msi` from
`rustpy.wxs`. It needs WiX 5.0.2 and the matching UI extension, both installed explicitly
(the script never downloads tools):

```powershell
dotnet tool install --global wix --version 5.0.2
wix extension add -g WixToolset.UI.wixext/5.0.2
```

The MSI installs per user into `%LOCALAPPDATA%\Programs\RustPy` without elevation. The
interactive installer shows a feature tree (Welcome, features, Ready; no license page):

| Feature | Contents | Default |
|---|---|---|
| `Core` | `rustpy.exe`, `THIRD-PARTY-NOTICES.txt`, install marker, Start menu shortcut, *Open with* registration (`Applications\rustpy.exe`) | required |
| `FileAssociations` | `.py`, `.pyi`, `.ipynb` → `RustPy.Python`, `RustPy.PythonStub`, `RustPy.Notebook` | on |
| `ContextMenu` | Explorer *Open with RustPy* (files), *Open Folder with RustPy* (folders, backgrounds) | on |
| `AddToPath` | the install folder appended to the user `PATH` | on |

Silent installs pick features with the standard properties, or with convenience properties
that switch an optional feature off (feature level 0) whatever `ADDLOCAL` says:

```powershell
msiexec /i rustpy.msi /qn                                    # everything
msiexec /i rustpy.msi /qn ADDLOCAL=Core                      # only the IDE and its shortcut
msiexec /i rustpy.msi /qn ADDLOCAL=Core,ContextMenu,AddToPath  # no file associations
msiexec /i rustpy.msi /qn ADDLOCAL=ALL REMOVE=FileAssociations # the same
msiexec /i rustpy.msi /qn ASSOCIATE_FILES=0                  # the same
msiexec /i rustpy.msi /qn ASSOCIATE_FILES=0 CONTEXT_MENU=0 ADD_TO_PATH=0
msiexec /x rustpy.msi /qn                                    # uninstall
```

Upgrades keep the features chosen for the previous MSI version (`MajorUpgrade` migrates
feature states); the first upgrade from an MSI without features installs the defaults.
Features can be added or removed later with *Change* in *Installed apps*, or
`msiexec /i rustpy.msi /qn ADDLOCAL=FileAssociations` / `REMOVE=FileAssociations`.

### MSIX (Microsoft Store)

The Store build is a full-trust desktop package (`runFullTrust`, entry point
`Windows.FullTrustApplication`, `Windows.Desktop` 10.0.17763.0 or later) of the unmodified
`rustpy.exe`, for x64 and arm64. The manifest template is
`packaging/windows/msix/AppxManifest.xml.in`; the logos in `msix/Assets` are rendered from
`packaging/linux/rustpy.svg` by `msix/generate-assets.py` (only unqualified sizes; scale
and `targetsize` variants would need a `resources.pri` from makepri.exe).

**Identity placeholders.** `packaging/windows/msix/identity.env` holds placeholder values
until the Partner Center account exists. After reserving the app name, copy them from
Partner Center › the app › *Product management › Product identity*:

| identity.env | Manifest | Partner Center field |
|---|---|---|
| `IDENTITY_NAME` | `Package/Identity/Name` | *Package/Identity/Name* (e.g. `12345RustPy.RustPy`) |
| `PUBLISHER` | `Package/Identity/Publisher` | *Package/Identity/Publisher* (`CN=<GUID>`) |
| `PUBLISHER_DISPLAY_NAME` | `Package/Properties/PublisherDisplayName` | *Package/Properties/PublisherDisplayName* |
| `DISPLAY_NAME` | `Properties/DisplayName`, `VisualElements/@DisplayName` | the reserved app name |

Each can also be set without editing the file through `RUSTPY_MSIX_IDENTITY_NAME`,
`RUSTPY_MSIX_PUBLISHER`, `RUSTPY_MSIX_PUBLISHER_DISPLAY_NAME` and
`RUSTPY_MSIX_DISPLAY_NAME` (for example as CI variables). The package version is the
`Cargo.toml` version as four parts with the last one 0 (`0.1.0` → `0.1.0.0`), which the
Store requires; every submission needs a higher version than the last one.

**Building on Linux/WSL** from the cargo-xwin cross builds:

```sh
cargo xwin build --release --target x86_64-pc-windows-msvc -p rustpy --features native-web-preview
packaging/windows/cross-build-arm64.sh
packaging/windows/build-msix.sh                    # every arch with a release rustpy.exe
packaging/windows/build-msix.sh --arch x64 --sign  # plus a test-signed copy and its .cer
```

It needs Microsoft's `makemsix` from the [msix-packaging](https://github.com/microsoft/msix-packaging)
SDK (`MAKEMSIX=/path/makemsix`, on `PATH`, or `--build-makemsix` to clone and build it into
`target/msix-tools`; the SDK needs CMake 3.29+, the script uses a pip copy when the system
one is older). makemsix writes the block map (SHA-256 per 64 KB block) and
`[Content_Types].xml` and validates the manifest against the AppX schemas. On Linux it can
only write flat bundles, so the `.msixbundle` comes from Windows.

**Building on Windows** with the Windows SDK's makeappx.exe (as `release.yml` does):

```powershell
packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc -NoBuild
packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc,aarch64-pc-windows-msvc -NoBuild -Bundle
packaging\windows\build-msix.ps1 -Target x86_64-pc-windows-msvc -NoBuild -TestSign
```

**Signing.** Store submissions are uploaded **unsigned**: the Store re-signs them with the
publisher certificate that matches `PUBLISHER`. Only sideloaded test packages need a
signature: `--sign` / `-TestSign` create a throw-away self-signed code-signing certificate
whose subject is exactly the manifest `Publisher`, sign a `*-test-signed.msix` copy
(osslsigncode 2.6+ on Linux, `apt install osslsigncode`; signtool on Windows) and export
`rustpy-msix-test.cer`. A tester trusts that certificate in `TrustedPeople` (never a root
store) before `Add-AppxPackage`; `qa/windows/run-msix-acceptance.ps1` does this and removes
it again.

**Submission steps** (once the account exists): reserve the name; fill in
`identity.env`; build the x64 and arm64 packages and the `.msixbundle` (or upload both
`.msix` files); run the Windows App Certification Kit on a Windows PC
(`appcert.exe test -appxpackagepath <bundle> -reportoutputpath report.xml`); create a
submission, upload the bundle under *Packages*, declare the `runFullTrust` restricted
capability and explain why (an IDE that runs interpreters, terminals and tools), fill in the
listing (description, screenshots, real artwork if the logo changes), age rating and
pricing, and submit for certification.

**What differs from the MSI:**

| | MSI | MSIX / Store |
|---|---|---|
| Install location | `%LOCALAPPDATA%\Programs\RustPy` | read-only `C:\Program Files\WindowsApps\<package>`; nothing is written beside `rustpy.exe` |
| `rustpy` in terminals | install folder added to the user `PATH` | app execution alias `%LOCALAPPDATA%\Microsoft\WindowsApps\rustpy.exe` (that folder is on `PATH` by default); no `PATH` edit |
| `.py`, `.pyi`, `.ipynb` | optional feature that registers RustPy ProgIds | declared file type associations: RustPy is offered in *Open with* and *Settings › Apps › Default apps*; Windows never lets a package take a type over |
| Explorer *Open Folder with RustPy* | `ContextMenu` feature (registry verbs) | not available: packaged context menus (`desktop4`/`desktop5` `FileExplorerContextMenus`) require a COM `IExplorerCommand` shell-extension DLL, which RustPy does not ship |
| Updates | RustPy's updater downloads the next `.msi` | the Store updates the package; RustPy detects package identity (`GetCurrentPackageFullName`, falling back to `rustpy-install.kind` = `msix`), never checks or downloads updates itself and says *Updates are managed by the Microsoft Store* in Help › Check for Updates and Settings › Updates |
| Settings, caches, logs | `%APPDATA%\rustpy` | the same paths; Windows may redirect new `%APPDATA%` files of a packaged app into the package's private `LocalCache`, which is removed on uninstall |

`rustpy --verbose --version` prints the detected install kind (`install: msix`,
`package-identity: yes`, `updates: Microsoft Store`).

## macOS

You need the Xcode command line tools for `codesign`, `lipo`, `install_name_tool` and
`hdiutil`; `sips`, `iconutil`, `qlmanage` and Perl ship with macOS. `create-dmg`
(`brew install create-dmg`) and `rsvg-convert` (`brew install librsvg`) are optional. Do not
have Homebrew's `unixodbc` installed while building (the build stops if it is): odbc-sys
would link it instead of the bundled library. To distribute without the Gatekeeper prompt,
you also need an Apple Developer ID.

```sh
packaging/macos/build-app.sh                    # build, RustPy.app, RustPy-<version>-arm64.dmg
packaging/macos/build-app.sh --no-build --no-dmg
# universal: build each architecture on a Mac of that architecture, then join them
scripts/build-macos-release.sh aarch64-apple-darwin   # on Apple silicon
scripts/build-macos-release.sh x86_64-apple-darwin    # on an Intel Mac
# copy both target/macos-evidence/<target> directories onto one Mac, then
packaging/macos/build-app.sh --universal --no-build
CODESIGN_IDENTITY="Developer ID Application: Example (TEAMID)" NOTARY_PROFILE=rustpy \
    packaging/macos/build-app.sh --universal --no-build
```

`scripts/build-macos-release.sh TARGET` first runs `packaging/macos/build-native-libraries.sh`,
which builds OpenSSL and the unixODBC driver manager (with its own libltdl) as shared
libraries from the upstream sources pinned in `packaging/macos/native-libraries.json`, for
macOS 11, with the install names `@rpath/<file>`. Building them here rather than taking
Homebrew's keeps the app independent of Homebrew and of the macOS version Homebrew's
bottles require, and gives both architectures the same versions (Homebrew no longer
provides Intel bottles of OpenSSL). It then links `rustpy` against them with the run path
`@executable_path/../Frameworks`, through `scripts/record-native-link.py` (map and `-t`
trace), and `scripts/prepare-macos-native-evidence.py inventory` attributes every linker
input and runtime dependency. The executable is packaged exactly as linked: the release
profile's debug information and rustc's stripping are switched off for this build. unixODBC
reads `odbcinst.ini` and `odbc.ini` from the Homebrew prefix of the architecture
(`/opt/homebrew/etc` or `/usr/local/etc`, where Homebrew-installed drivers register);
`ODBCSYSINI` overrides it.

`target/macos/RustPy.app` contains:

- `Contents/MacOS/rustpy` and `Contents/PkgInfo`;
- `Contents/Frameworks/libcrypto.3.dylib`, `libssl.3.dylib` and `libodbc.2.dylib`, each
  joined from the builds of both architectures with `lipo`;
- `Contents/Info.plist`: bundle id `dev.rustpy.RustPy` (or `$BUNDLE_ID`), the version from
  `Cargo.toml`, the Developer Tools category, Retina support, automatic graphics switching
  and the minimum macOS of `native-libraries.json` (11.0);
- `Contents/Resources/rustpy.icns`. The script renders it from the SVG (`rsvg-convert`,
  `magick` or Quick Look, then `sips` and `iconutil`) or copies it from `--icon FILE.icns`.
  When neither is possible, the SVG is stored as a placeholder and Finder shows the generic
  icon.

The app is signed with `CODESIGN_IDENTITY` (hardened runtime, timestamp) or, without it, ad
hoc, which Apple Silicon requires. The disk image comes from `create-dmg` if installed (a
Finder window with an *Applications* drop link; the Finder scripting is skipped when `CI` is
set, as on GitHub Actions). Otherwise it comes from `hdiutil create -format UDZO`, with an
`Applications` symlink. With `NOTARY_PROFILE` (a profile saved by
`xcrun notarytool store-credentials`), the disk image is also notarized and stapled.

Before signing, `scripts/prepare-macos-native-evidence.py manifest` checks that each slice
of the universal executable is byte for byte the recorded link output of its architecture
and that each library in `Contents/Frameworks` is the one built for each architecture, and
writes the runtime manifest. `packaging/stage-native-licenses.py` then stages
`RustPy-<version>-<arch>-native-licenses.zip` beside the disk image: the exact OpenSSL,
unixODBC, Rust and native crate sources, licence texts, the build records, and build and
replacement instructions. The bundled libraries' licence texts are in
`packaging/NOTICE-macos-bundled-libraries.txt` (regenerate it with
`python3 scripts/prepare-macos-native-evidence.py notice --sources DIR --output FILE` after
changing the pins, then run `packaging/update-notices.py`).

The release workflow (`macos=true`) builds each architecture on its native runner (`macos-15`
and `macos-15-intel`), joins them in the `macos` job and runs `scripts/test-macos-package.sh`
on the disk image on both runners: it mounts the image, checks the version, the signature,
that every Mach-O file holds arm64 and x86_64 code for macOS 11 and refers to nothing outside
macOS and the app, then moves Homebrew's OpenSSL, unixODBC and libtool aside and starts
`rustpy --version` and `--help` (recording with `DYLD_PRINT_LIBRARIES` that the bundled
libraries are the ones loaded). The workflow has no Developer ID, so the published app is
signed ad hoc and not notarised: Gatekeeper blocks the first start of a downloaded copy until
the user opens it with Control-click › *Open* or allows it in *System Settings › Privacy &
Security*. Only macOS 15 is tested; the declared minimum, macOS 11, is not.

The app itself has two macOS limitations:

- Apps started from Finder or the Dock inherit launchd's minimal `PATH`, so a Homebrew Python
  in `/opt/homebrew/bin` is not discovered. Select it in *Settings › Project › Python
  Interpreter*, or start `RustPy.app/Contents/MacOS/rustpy` from a terminal.
- winit does not deliver Finder "open document" events (an app has to install its own
  `NSApplicationDelegate` for `application:openURLs:`), so the bundle declares no document
  types and offers no *Open With* entry yet.

## Icons

`packaging/linux/rustpy.svg` is the single source of every icon. It uses only filled shapes in
solid colours, so librsvg, resvg, browsers, Quick Look and ImageMagick's built-in renderer
all draw it the same way, and it stays legible at 16 px. `build.ps1` and `build-app.sh`
render the `.ico` and `.icns` at build time. To make them by hand:

```sh
magick -background none -density 384 packaging/linux/rustpy.svg \
    -define icon:auto-resize=256,128,64,48,32,16 packaging/windows/rustpy.ico
rsvg-convert -w 1024 -h 1024 -o icon-1024.png packaging/linux/rustpy.svg   # then sips + iconutil
```

Cargo embeds the committed `packaging/windows/rustpy.ico` in `rustpy.exe` so File Explorer
shows the RustPy icon. Native MSVC builds use `rc.exe` from the Windows SDK, cross-MSVC
builds use `llvm-rc`, and Windows GNU builds use MinGW `windres`. Installer shortcuts also
use `rustpy.ico`.

## Release checklist

The complete checklist is in [docs/release.md](../docs/release.md); the packaging steps are:

1. Bump `version` in the root `Cargo.toml`. Run `cargo clippy --workspace --all-targets`,
   `cargo test --workspace` and the headless smoke test (`scripts/smoke.sh`).
2. Dispatch `.github/workflows/release.yml` by hand (`workflow_dispatch`) with
   `publish=false` for a dry run. By default it builds Windows x64 and ARM64 portable ZIPs,
   setup executables and MSI installers on native runners, and the Linux tar archives,
   `.deb`, `.rpm` and AppImage packages (`linux`, on by default), which are published with the
   release when their jobs pass; `sandbox_packages=true` builds and tests the Snap and the
   Flatpak bundle as workflow artifacts; `macos=true` builds and tests the macOS disk image,
   which is published when it passes. The Microsoft Store jobs stay disabled.
3. `scripts/build-windows-release.ps1` builds with the static CRT and records the compiler,
   SDK, final LINK invocation, map and library trace. The native evidence producer verifies
   the actual executable, retains matching Rust/native crate sources and Microsoft vendor
   redistribution terms, and supplies `RUSTPY_NATIVE_RUNTIME_MANIFEST` to all three Windows
   packagers. Missing evidence or unclassified native inputs stop packaging.
4. `scripts/test-windows-packages.ps1` requires disposable GitHub-hosted Windows runners and
   isolated settings. It checks archive/licence contents, portable CLI commands, silent fresh
   install, same-version reinstall, MSI repair, optional associations/context menus/PATH, and
   uninstall with settings preserved. Review the retained acceptance report and installer logs.
   GUI, interactive installer, earlier-version upgrades, accessibility, browser integration
   and signing are separate checks; successful silent acceptance does not establish them.
5. Inspect the actual dry-run packages and complete the remaining evidence, installation
   and signing checks in the full checklist before dispatching with `publish=true`. Record
   unsigned packages and unperformed checks in the release notes. For other distributions,
   inspect `.deb` files with `dpkg-deb --info` and `--contents`, and mount the macOS `.dmg`
   and run `spctl -a -vv RustPy.app`.
6. Publication waits for both Windows jobs, including their installation checks, using the
   workspace version and exact workflow revision. `scripts/publish-release.sh` verifies that
   `SHA256SUMS` covers exactly the expected packages and licence evidence bundles and
   checks their hashes. It creates a draft or resumes
   an existing unpublished draft, updates its target and notes, uploads packages and
   checksums, then publishes. Existing tags and published releases are refused; failures
   may leave a draft for inspection. The Linux packages are included when both Linux jobs
   passed; a failed or unrequested Linux job leaves them out, which the release notes
   state, and does not gate Windows publication. The macOS disk image is included in the
   same way when the `macos` job and both `macos-acceptance` jobs passed.

## Bundled resource notices

Every package carries the project `LICENSE` and `THIRD-PARTY-NOTICES.txt`, the
licence and notice texts that must accompany the binary. The corresponding source of
the covered components (the MPL-2.0 packages and native crate sources, the Rust
source archives) and the artifact-specific licence evidence are not inside the
packages: each build publishes them once, beside its packages, as a separate
licence evidence bundle whose name ends in `-native-licenses.zip`
(`rustpy-<version>-windows-<arch>-native-licenses.zip` for the Windows release; the
other recipes name it after their package). The notices say where to find it, and a
release publishes it as a release asset covered by `SHA256SUMS`.

`packaging/stage-native-licenses.py` creates the bundle offline from the Cargo cache
(or vendored Cargo sources). Any release executable requires a reviewed
`RUSTPY_NATIVE_RUNTIME_MANIFEST` binding its SHA256 and explicitly declaring
system/toolchain static native components (or an empty list when none are present).
Bundled runtime libraries require exact source archives, license texts and
replacement instructions. Microsoft runtime records use the vendor evidence schema
with retained redistribution terms and actual linkage inventories; standalone vendor
library archives are not included. Unknown runtimes stop packaging. Regenerate the
binary hash after staging/stripping. Make that manifest and its referenced files
available inside the Snap build environment too (the Flatpak's gate runs on the host
after flatpak-builder). Host libraries are supplied by the system.

Because the bundle no longer travels with the packages, staging also fails when a
licence or notice text it retains is missing from `THIRD-PARTY-NOTICES.txt`: the
crate and native-component texts, `packaging/NOTICE-native-runtime-dependencies.txt`
(regenerate with `scripts/collect-native-licenses.py --notice-only`), the Rust
standard library and compiler-rt texts in `packaging/NOTICE-rust-runtime.txt`
(regenerate from the official archives with `packaging/stage-native-licenses.py
--rust-runtime-notice packaging/NOTICE-rust-runtime.txt --rust-source
rust-src-<version>.tar.xz --compiler-rt-source rustc-<version>-src.tar.xz`), the
WebView2 SDK licence, and a statement naming each Microsoft runtime whose terms are
kept as documents. Then run `python3 packaging/update-notices.py`. A Windows release
build checks again, before packaging a restored binary, that the bundle describes
that executable, commit and target.

Packaging recipes reject missing or stale retained notices before building or staging
artifacts; Python 3 is required (the `python` command on Windows).

macOS records `binary_stage: pre-sign`: the linkage manifest hashes the staged
executable before code signing, so the evidence bundle published beside the DMG
describes the pre-sign code. Verify the final signed artifact separately with the
release checksums.

`THIRD-PARTY-NOTICES.txt` preserves licenses and notices for every registry
package in the application, QA and fuzz lockfiles, embedded resources and vendored
GUI sources. Regenerate Cargo evidence with `python3 scripts/generate-cargo-notices.py`
after dependency changes, then update the aggregate with
`python3 packaging/update-notices.py`; verify source-text drift with
`python3 packaging/update-notices.py --check` before packaging. Missing source
texts fail rather than producing an incomplete bundle. This is separate from
the Cargo dependency license/advisory gate.

The archive and Windows installers ship `LICENSE` and `THIRD-PARTY-NOTICES.txt` beside
the executable; macOS ships them in `RustPy.app/Contents/Resources`; Linux native
packages, AppImage, Snap, Flatpak and user-prefix installs ship them in
`share/doc/rustpy` under their respective install roots. Keep them, and the offer of
the matching evidence bundle, when redistributing the binary. The source-only
Black test corpus retains its own license/provenance beside the fixtures.
