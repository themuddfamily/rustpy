# Release checklist

Use this list when preparing a RustPy release. Dispatch `.github/workflows/release.yml`
by hand with `publish=false` for a dry run, then use `publish=true` only after its artifacts
have been checked. The default run builds and tests the Windows x64 and ARM64 packages and
the Linux x86_64 and aarch64 packages. Its inputs:

- `linux` (default `true`) builds the tar archive, `.deb`, `.rpm` and AppImage for x86_64 and aarch64
  with their licence evidence and runs `scripts/test-linux-packages.sh` on them. When the
  run publishes, the Linux packages join the release if both Linux jobs passed; a failed
  Linux job leaves them out (the release notes say so) and does not hold back the Windows
  packages.
- `sandbox_packages` (default `false`) builds the Snap for both architectures, installs it on the runner and
  keeps it as a workflow artifact. It is not published.
- `macos` (default `false`) builds the universal disk image (Apple silicon and Intel, macOS 11
  or newer) with its licence evidence and runs `scripts/test-macos-package.sh` on it on both
  architectures. When the run publishes, the disk image joins the release if it was built and
  passed both acceptance jobs; otherwise it is left out like the Linux packages. It is signed
  ad hoc and not notarised, so the release notes tell users that Gatekeeper asks on first
  launch: see the macOS section of [packaging/README.md](../packaging/README.md).
- `windows=false` skips the Windows packages for a dry run of the other platforms; nothing
  can be published without them.

`sandbox_packages=true` also builds the Snap and the Flatpak bundle on x86_64 and aarch64, tests
their command-line start and keeps them, with their licence evidence, as workflow artifacts;
they are not published. The Microsoft Store jobs remain disabled. The Linux job also builds
the AppImage, with its runtime built from the pinned sources in `packaging/linux/appimage`.

1. **Pick the revision.** Start from a clean checkout of the commit to release. Update
   `version` in the root `Cargo.toml` and move the `[Unreleased]` entries of
   [CHANGELOG.md](../CHANGELOG.md) under the new version and date.
2. **Run the quality gates** in [quality.md](quality.md) on that revision: fmt, Clippy, unit
   and doc tests, the `qa/` suite, cargo-deny and the headless smoke test. Record the
   revision, toolchain, platform, test counts, ignored tests and any remaining failures.
   Older screenshots or results from another revision do not count.
3. **Review dependencies and notices.** Review `Cargo.lock` changes, advisories and licences,
   vendored code, fonts, grammars and corpus provenance. Make sure no secrets, tokens, trust
   stores or machine-specific paths are in the tree or the artifacts. Then run:
   ```sh
   python3 scripts/generate-cargo-notices.py --check
   python3 packaging/update-notices.py --check
   ```
   After dependency updates, regenerate the [Cargo inventory](dependency-licenses.csv) and
   the notices with `scripts/audit-dependency-licenses.py`, `scripts/generate-cargo-notices.py`
   and `packaging/update-notices.py`, in that order, and review the pinned upstream overrides
   for new versions.
4. **Prepare native licence evidence** for the actual staged binary and toolchain as described
   in [native-license-evidence.md](../packaging/native-license-evidence.md), including system
   libraries linked statically, and set `RUSTPY_NATIVE_RUNTIME_MANIFEST`. AppImage builds build
   their runtime from pinned sources with its own evidence (`packaging/linux/appimage`). Offline vendored builds
   need the original `.crate` archives in the Cargo cache or `RUSTPY_NATIVE_CRATE_CACHE`.
   Packaging stops when notices, covered sources or linkage declarations are missing.
   The workflow compiles once per commit and target (`build-binary`) and packages in a
   separate job (`package`). With `reuse_binary` (the default), a later dispatch on the same
   commit packages the binary an earlier run built, together with the licence evidence
   produced by that build, in about three minutes; set `reuse_binary=false` to compile again.
   The Windows workflow uses `scripts/build-windows-release.ps1` with the static CRT. It
   records the exact toolchain, final LINK invocation, map and library trace, then calls
   `scripts/prepare-windows-native-evidence.py` to verify the actual executable and produce
   its manifest. Evidence includes matching Rust/native crate sources and the recorded
   Microsoft SDK/runtime redistribution terms; unknown or mismatching inputs fail packaging.
5. **Build the artifacts** with the [packaging recipes](../packaging/README.md): Linux packages,
   Windows Inno Setup and WiX 5.0.2 (with `WixToolset.UI.wixext/5.0.2`), the macOS bundle and
   DMG. `native-web-preview` needs each platform's browser SDK. A cross-build does not replace
   a native test. Check that every artifact contains `LICENSE` and `THIRD-PARTY-NOTICES.txt`,
   and that each build's licence evidence bundle (`*-native-licenses.zip`, published beside
   its packages, not inside them) holds the covered sources and build instructions. Staging
   fails when the bundle retains a licence text that the notices lack. On macOS the linkage
   manifest describes the executable before signing (`binary_stage: pre-sign`); verify the
   signed artifact with the release checksums. The macOS executable is linked through the
   recorder per architecture (`scripts/build-macos-release.sh`), and
   `scripts/prepare-macos-native-evidence.py` binds each slice of the universal executable and
   each library in `Contents/Frameworks` to its recorded build. The Windows build stages the bundle once and
   checks it against the executable before packaging. Publication requires all three packages
   and the `rustpy-<version>-windows-<arch>-native-licenses.zip` asset for each architecture.
6. **Test installation** on each supported OS and architecture: fresh install, upgrade,
   launcher and file associations, uninstall (settings are kept), and a portable
   configuration directory. Test the update check: manifest, hash and signature verification,
   rejection of corrupt or partial downloads, and cancellation. Use a separate test profile,
   not your own settings.
   `scripts/test-windows-packages.ps1` runs silent native acceptance only on disposable
   GitHub-hosted Windows runners, using isolated settings. It checks archive/licence contents,
   portable CLI commands, fresh installation, same-version reinstall, MSI repair, optional
   associations/context menus/PATH, and uninstall with settings preserved. Review its retained
   `acceptance.json` and installer logs. These checks do not establish GUI, interactive
   installer, earlier-version upgrade, accessibility or embedded-browser acceptance.
7. **Checksums and signing.** Generate `SHA256SUMS` with `scripts/release-checksums.py`,
   verify the candidate artifacts against it independently, then sign and notarise.
   The Windows workflow does not perform code signing; release notes must record unsigned
   packages and any unperformed signing/notarisation checks explicitly.
8. **Release notes.** Generate them from the changelog (`scripts/release-notes.sh`) and make
   sure they state the verified platforms, optional dependencies and known limitations
   honestly (see [review-backlog.md](review-backlog.md)).
9. **Publish.** Tag `vX.Y.Z` (pre-releases `vX.Y.Z-eap.N` or `vX.Y.Z-beta.N`) on the released
   revision, upload the artifacts and checksums to a draft GitHub release, review it, and
   publish. For workflow publication, `scripts/publish-release.sh` checks that
   `SHA256SUMS` covers exactly the expected packages and licence evidence bundles (the six
   x64/ARM64 ZIP, setup EXE and MSI packages, plus the Linux tar archives, `.deb`, `.rpm`
   and AppImage packages when the Linux jobs passed) and verifies their hashes. It creates a draft
   or resumes an unpublished one, updates
   its target revision and notes, uploads all assets and checksums, then publishes.
   Let the workflow create its tag; existing tags and published releases are refused.
   Keep local artifacts and evidence until the release is out.
