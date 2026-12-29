## 2026-12-27 — Upstream 0.24.6

| | |
|---|---|
| APK | `photocraft-0.24.6-arm64-v8a-20261227.apk` — 93.1 MiB — sha256 `6a13bc57afd272e425b91ee7a0b85b837a45eaa7ca73c8e4dc46fa3e5f3fca8d` (built 2026-12-29, locally signed) |
| Upstream pin | `3d66f4ef4448acd3ff969884df052d4b8cacf2f7` — tag `v0.24.6` (was `0.23.1`) |
| Package | `ai.storyteller.photocraft` — versionName `0.24.6`, versionCode `16783366`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |
| ELF page alignment | `0x4000` (16 KB) — Android 16 compatible |

### Changed
- Re-ported to upstream `0.24.6`. The patch is 3 files (`Cargo.toml`, `Cargo.lock`,
  `crates/ui-egui/Cargo.toml`): `winit` resolves from `vendor/winit`, `rfd` from `vendor/rfd`, and
  `crates/ui-egui/Cargo.toml` gates `eframe`'s `accesskit` feature and `craft`'s `platform-trash`
  feature off Android (`platform-trash` pulls the `trash` crate, which has no Android backend; the
  port leaves `Services::trash` unset).
- **Shell reworked for the 0.24.6 host `Files` service.** Every file dialog now goes through
  `craft::host::Files` (`Services::files`), whose `pick` returns a ticket and whose `take_answer`
  yields the answer on a later frame. `src/files.rs` adds `AndroidFiles` over the in-app picker:
  `pick` queues the dialog, `take_answer` collects `Picked::Paths` / `Picked::Saved` (a Save answer
  carries the chosen path and no bytes; the app writes through `Services::write`), `save` writes the
  bytes it was handed atomically, `last_folder` remembers the folder per purpose, and `forget`
  cancels. `src/file_picker.rs` was rewritten to a thread-local receiver model
  (`request_in` / `draw` / `cancel`), keeping `EXT_DIR`, `media_dir`, `fonts_dir`, `register_fonts`,
  the roots, the tips, the folder dialog and multi-select.
- **`Services` rebuilt for 0.24.6.** Preferences now use `craft::settings::SettingsStore` opened with
  `photocraft_engine::prefs::store_options(Some(data_dir))` under `Services::settings`; the shell
  calls `PhotocraftApp::setup_window` and `PhotocraftApp::with_context`, keeps `background_jobs =
  true`, forwards `on_exit` (tool memory, placements, `at_exit`) through the wrapper and ends the
  process after `run_native` returns (a `ViewportCommand::Close` ends the eframe loop without ending
  the Android process).
- `apps/photocraft-android/src/file_picker.rs` `register_fonts`: the new font catalog scans no
  Android folders (`Os::None` on Android), so the shell now walks `/system/fonts`, `/product/fonts`,
  `/system_ext/fonts`, `/vendor/fonts` and the app's `Fonts` folder and adds each font file to
  `photocraft_text::fonts::installed_catalog()` via `craft-font-catalog`'s `Catalog::add_file`
  (`Source::System` / `Source::App`).
- Added `vendor/rfd/`: craft's new `dialogs` feature pulls `craft-dialogs`, which depends on
  `rfd` 0.17.2 — a crate with no Android backend (`backend.rs` compiles no module for the target).
  `vendor/rfd` is 0.17.2 plus one `#[cfg(target_os = "android")]` backend whose dialogs answer
  "cancelled" (the app draws its own picker), wired through `[patch.crates-io] rfd = { path =
  "vendor/rfd" }`.

## 2026-11-28 — Rebuilt and republished (physical-mouse right-click round)

| | |
|---|---|
| APK | `photocraft-0.23.1-arm64-v8a-20261128.apk` — sha256 `994260e3837569448a6532ed4ab0ed0cc56f4c121f2cd9a1529e43beb401609b` (built 2026-11-28, locally signed) |
| Upstream pin | `327c4cc82e737a3e0af7c147a477126d77525495` (upstream `0.20.1`) — was `2df9f8077` (`0.19.0`) |
| Package | `ai.storyteller.photocraft` — versionName `0.20.1`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |
| ELF page alignment | `0x4000` (16 KB) — Android 16 compatible |

### Changed
- Rebuilt and republished so the current binary is easy to identify by date. No upstream
  version change and no port source change: this APK is byte-identical to the previous build
  and carries the same code, including the physical-mouse fix (an external mouse's right
  button is a real secondary click; long-press-to-menu no longer applies to a mouse).

## 0.23.1 (2026-11-18) — shared winit fix: physical mouse right button

- **Physical mouse: right button is a real secondary click; long-press-to-context-menu no longer
  applies to a mouse.** `vendor/winit/src/platform_impl/android/mod.rs` now reports
  `CursorMoved` + `MouseInput` for a real mouse/trackpad instead of flattening every motion event
  into a `Touch`, so egui sees a pointer device: the right button arrives as a secondary click and
  its `any_touches() && is_long_press()` heuristic stops firing for a mouse. Buttons are diffed from
  the reported button state so Android's duplicate `ACTION_DOWN/UP` + `ACTION_BUTTON_PRESS/RELEASE`
  pairs change each button exactly once; hover moves are forwarded too. Finger input is untouched,
  and a device that reports no button state keeps the old touch path.
- Same upstream version as the 2026-11-12 round (v0.23.1, commit 45066c482) — no upstream update.
- The 4-file canonical patch applied cleanly to a fresh `git reset --hard v0.23.1` tree: all hunks
  present (`Cargo.toml` winit `vendor/winit` path, `crates/text/src/fonts.rs` `set_extra_font_dirs`,
  `crates/ui-egui/Cargo.toml` accesskit target split, `Cargo.lock`). No hand re-ports.
- `cargo check -p photocraft-android --target aarch64-linux-android` passes (warnings only);
  `cargo apk build --release` compiled `winit v0.30.13 (/…/photocraft-build-new/vendor/winit)`.
- APK: photocraft-0.23.1-arm64-v8a-20261118.apk (sha256 994260e3837569448a6532ed4ab0ed0cc56f4c121f2cd9a1529e43beb401609b)

## 0.23.1 (2026-11-12)

- Re-port to upstream v0.23.1 (commit 45066c482), which includes the 0.23.0 major bump plus the
  0.23.1 patch.
- The shipped 4-file canonical patch applied cleanly to v0.23.1 — all hunks present (no missing
  staged hunks this round): `Cargo.toml` winit `vendor/winit` path, `crates/text/src/fonts.rs`
  `set_extra_font_dirs` + Android font dirs, `crates/ui-egui/Cargo.toml` accesskit split, and the
  `Cargo.lock` entry. No hand re-ports; no changes to the shell crate.
- `cargo check -p photocraft-android --target aarch64-linux-android` passes (warnings only).
- APK: photocraft-0.23.1-arm64-v8a-20261112.apk (sha256 2c4eff576f9073970d6198ff9e3044047b1e1be9e5c90136d22f55b9f2564825)

## 0.22.0 (2026-11-09)

- Re-port to upstream v0.22.0 (commit 5000240c6).
- Patch applied cleanly; the previous canonical patch had dropped three staged hunks
  (`Cargo.toml` winit path, `crates/text/src/fonts.rs` font dirs, `crates/ui-egui/Cargo.toml`
  accesskit split), which were re-applied and are now included in the regenerated patch.
- `cargo check -p photocraft-android --target aarch64-linux-android` passes with no shell changes.
- APK: photocraft-0.22.0-arm64-v8a-20261109.apk (sha256 df24279b238b9c33c4b5701492d0ae6c36a0286ef73fbba0328902a5146ce3c2)

## 0.21.0 (2026-11-07)

- Re-port to upstream v0.21.0 (commit efb7ebd0c).
- Patch applied cleanly.
- APK: photocraft-0.21.0-arm64-v8a-20261107.apk (sha256 fe6f3f3463d2f53b5b0bac4076f7b415941393490e655b95747cbd4053ba5c7d)

# Changelog

## 2026-11-04 — Re-pinned to upstream 0.20.1

| | |
|---|---|
| Upstream pin | `327c4cc82e737a3e0af7c147a477126d77525495` (upstream `0.20.1`) — was `2df9f8077` (`0.19.0`) |
| APK | `photocraft-0.20.1-arm64-v8a-20261104.apk` — sha256 `ebd39e91073d7cd6a3c449c057d85434b53c42d6c94fd2de48ff2032b246743e` |
| Package | `ai.storyteller.photocraft` — versionName `0.20.1`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |

### Changed
- **The upstream pin moved from 0.19.0 to 0.20.1.** The existing port patch applied cleanly (hunk offsets shifted only); no semantic re-derivation was needed. `cargo check -p photocraft-android --target aarch64-linux-android` passes with no changes to the shell crate.
- **Patch regenerated** against the 0.20.1 base and verified with `git apply --check` against a pristine `git archive v0.20.1` tree.

## 2026-10-30 — The system clipboard (text)

| | |
|---|---|
| APK | `photocraft-0.17.0-arm64-v8a-20261030.apk` — sha256 in `SHA256SUMS.txt` beside the build |
| Package | `ai.storyteller.photocraft` — versionName `0.17.0`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |

### Changed
- **The system clipboard works for text (`src/clipboard.rs`).** Ctrl+C/X/V now produce
  `Event::Copy`/`Cut`/`Paste` (the Android backend never reports modifiers, so `egui-winit` never
  did), Paste reads `ClipboardManager` through JNI, and `OutputCommand::CopyText` is written back
  with `ClipData.newPlainText`. Ctrl+Shift (Copy Merged) and Ctrl+Alt (Paste Special) still reach
  the app. Plain text only: the image clipboard fields on `Services` stay unset.

## Unreleased — re-pinned to upstream 0.17.0, Android 16 (16 KB page size)

| | |
|---|---|
| Upstream pin | `b8c3f3aa8e2918032cadc0e042664414a03be333` (upstream `0.17.0`) — was `7a6058e` (`0.7.0`) |
| Package | `ai.storyteller.photocraft` — versionName `0.17.0`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |
| ELF page alignment | `0x4000` (16 KB) — Android 16 compatible |

### Changed
- **The upstream pin moved from 0.7.0 to 0.17.0.** Both patched upstream files were re-derived
  against the new tree; the old hunks did not apply and the patch was rebuilt from the new base.
- **Android 16 page-size compatibility.** The native library is linked with
  `-Wl,-z,max-page-size=16384`, so every `LOAD` segment is 16 KB aligned. Android 16 shows a
  compatibility warning for a 4 KB-aligned app on a 16 KB-page device; this build is not one.

### Fixed
- **`Services::import` takes the whole `ImportOptions`** upstream now carries a second option (the
  raw demosaic method), so the shell passes the options through instead of a bare SVG depth.
- **The in-app picker answers a folder request.** Upstream added
  `FileDialogRequest::Folder { initial_dir }`; the picker browses folders only and answers the
  folder the user is in.


## v0.1.1 — 2026-10-13 (scrolling, modifiers, fonts, picker wording)

| | |
|---|---|
| APK | `photocraft-0.7.0-arm64-v8a-20261013.apk` (25.2 MB) — supersedes the v0.1.0 asset, same signing key |
| sha256 | `4cfcfc2a87399f23c3af67c4eb16907e58550f648dc09c9a716c15377a926e27` |
| Built from | upstream `storytold/photocraft` @ `7a6058e6b4a5dbb725e75e97f7ee019d2bfb7f0f` + this repository at the commit that released it |
| Package | `ai.storyteller.photocraft` — versionName `0.7.0`, versionCode `16779008`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |

### Changed
- **A save no longer blocks the event loop.** Long commands and the document write now run through the
  app's background-job path (`background_jobs = true` plus the worker-thread `save_file` service that
  path needs), instead of inline on the event loop — the ~5-second stall that had Android offering
  *Force close* mid-save.
- **Picker wording corrected.** An empty folder in shared storage no longer tells a user who *has*
  granted *All files access* to grant it; the note is conditional and leaves the decision to the user.
  The USB tip now depends on the folder (`Android/data` cannot be reached over a cable; `Android/media`
  can).

### Notes
The build was made from exactly the source in this repository (upstream pin + the patch + the port
crate) and signed with the same local test key as v0.1.0, so it installs over it.


## v0.1.0 — first published port (PhotoCraft 0.7.0)

| | |
|---|---|
| APK | `photocraft-0.7.0-arm64-v8a-fonts-keys.apk` (25.2 MB) |
| sha256 | `314cf5dbc062c3bcef8233f55d89a2b3a627c881760c0d4eb6a12033de373cc9` |
| Built from | upstream `storytold/photocraft` @ `7a6058e6b4a5dbb725e75e97f7ee019d2bfb7f0f` + `patches/0001-photocraft-android-port.patch` + `apps/photocraft-android/` |
| Package | `ai.storyteller.photocraft` — versionName `0.7.0`, minSdk 26, targetSdk 35 |
| ABI | `arm64-v8a` only |
| Signature | throwaway local test key, not an official key |

### In this release
- Android shell crate: NativeActivity entry point, preferences under the app's own data directory,
  file logger, single-window lifecycle.
- In-app file picker drawn with egui, with readable-root probing, "Show all files", hidden-file
  count, and a locked root that names the permission it needs.
- Edge-to-edge fix for `targetSdkVersion 35` (`res/values/styles.xml`, variant B immersive).
- **File ▸ Exit** now really ends the process (it previously appeared to hang on a stale close).
- **Ctrl / Shift / Alt** work: the platform reports no modifiers, so they are tracked from key events
  and re-injected (5 host unit tests, all passing).
- **System fonts** (`/system/fonts` and friends) plus a USB-visible *Fonts* folder a user can drop a
  `.ttf` into.
- HEIC/HEIF opening enabled by default (as the official builds compile it).
- App icon (adaptive) and launcher label; `MANAGE_EXTERNAL_STORAGE` + media permissions declared.


### Known issues
See *Known gaps* in the [README](README.md) and [`docs/PORT-NOTES.md`](docs/PORT-NOTES.md).
