//! PhotoCraft on Android (arm64-v8a): the real engine and egui shell, running
//! on winit's NativeActivity backend.
//!
//! # What this crate is
//!
//! A shell around the *unmodified* PhotoCraft crates — `photocraft-engine` (the
//! document model and command registry), `photocraft-io` (PSD and flat codecs)
//! and `photocraft-ui-egui` (the egui UI). Nothing in those crates is patched.
//! This crate supplies only what `apps/photocraft` would normally supply: the
//! [`Services`] implementation, the window options, and the entry point.
//!
//! # Why a separate crate, and not a feature on `apps/photocraft`
//!
//! That crate cannot build for Android as written: it depends on `rfd` (native
//! file dialogs), `arboard` (OS clipboard) and `open`, all of which are
//! desktop-only. `rfd` fails with `the trait bound FileDialog:
//! FilePickerDialogImpl is not satisfied` and `arboard` with `cannot find Set in
//! module platform` — they have no Android backends at all.
//!
//! Those uses are confined to that crate's `services.rs`, and
//! `photocraft_ui_egui::Services` is a plain struct of `Option` values that
//! derives `Default`. So the fix is not to patch the app but to build a
//! platform that supplies what it can and omits the rest — which is exactly what
//! `Services` was shaped for.
//!
//! # Which half of the seam this shell fills (0.24.6)
//!
//! PhotoCraft 0.24.6 reaches every file dialog through the host's
//! [`craft::host::Files`] service (`Services::files`), with a ticket returned at
//! once and the answer taken on a later frame. On the desktop that service wraps
//! `rfd::FileDialog`, which has no Android backend. This shell supplies its own
//! implementation (`src/files.rs`) over the in-app picker (`src/file_picker.rs`):
//!
//! - **Open / Save As / Choose Folder** — [`Files::pick`](craft::host::Files::pick)
//!   opens the picker and answers `Picked::Paths` or `Picked::Saved { path, .. }`.
//!   The app reads chosen files itself and, after a Save answer, writes through
//!   `Services::write` / `Services::write_new`, which record the document's path.
//! - **Preferences** — `Services::settings` points the framework's `SettingsStore`
//!   at the app's own data directory (`preferences.json` is migrated on first
//!   run by `photocraft_engine::prefs::store_options`); the app's own frame loop
//!   saves it.
//! - **Crash recovery** — `recovery_services(data_dir)` wires the `.pcraft`
//!   autosave store in the private data directory, as the desktop does.
//! - **Saves on a worker thread** — `Services::save_file` encodes and writes off
//!   the event loop (`background_jobs = true`), so a large PSD cannot freeze the
//!   window or invite Android's "app isn't responding" dialog.
//!
//! # What Android cannot do yet
//!
//! These are honest gaps, not oversights:
//!
//! - **No system file dialogs.** Android's Storage Access Framework needs Java
//!   to receive `onActivityResult`, and `android-activity` 0.6 does not expose
//!   `startActivityForResult`. The port draws its own picker over the app's
//!   private folder and shared storage (see `file_picker`).
//! - **No clipboard image transfer.** `arboard` has no Android backend.
//! - **No stylus pressure, tilt or rotation.** `crates/tablet` implements macOS
//!   AppKit and Linux X11 XInput2 only, so `#[cfg]`s it to a no-op here and a
//!   pen degrades to ordinary touch. Android does expose those values on
//!   `MotionEvent`, so a backend is writable — but it does not exist yet.
//! - **No system trash.** `trash` has no Android backend; `Services::trash` is
//!   left `None` and marking a raw for deletion moves nothing on disk.
//!
//! Editing itself is unaffected: document model, history, the 500+ command
//! registry, the CPU compositor and the wgpu GPU canvas are all
//! platform-neutral.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use craft::window::desktop::{Desktop, DesktopKind};
use craft::window::policy::{Decision, Frame};
use photocraft_doc::Document;
use photocraft_engine::Session;
use photocraft_ui_egui::{ExportSettings, FileStamp, PhotocraftApp, Recoverable, Services};

mod clipboard;
mod file_picker;
mod files;
mod touch_scroll;
mod intents;
mod modifiers;

/// The app's private data directory, captured in `android_main` before any
/// service closure runs.
///
/// `internal_data_path()` needs no runtime permission — it is the app's own
/// sandbox — which is why preferences, crash recovery and exports land here
/// rather than in shared storage.
static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Mirrors the desktop shell's `export_options`
/// (`apps/photocraft/src/services.rs`), so Export As behaves identically.
fn export_options(settings: &ExportSettings) -> photocraft_io::ExportOptions {
    let mut opts = photocraft_io::ExportOptions::default();
    if let Some(q) = settings.jpeg_quality {
        opts.encode.jpeg_quality = q;
    }
    opts.encode.webp_lossless = settings.webp_lossless;
    if let Some(q) = settings.webp_quality {
        opts.encode.webp_quality = q;
    }
    opts.tiff_layers = settings.tiff_layers;
    opts.xmp = if settings.xmp_all {
        photocraft_io::XmpEmbed::All
    } else {
        photocraft_io::XmpEmbed::None
    };
    opts.tga_bits = settings.tga_bits;
    opts
}

/// Encode and write on a worker thread (`Services::save_file`).
///
/// Mirrors the desktop shell's `save_through`. With background jobs on the app uses this instead
/// of `export` + `write` (`write_document`), so a large save cannot stall the event loop — which
/// on Android is the difference between a progress tab and the watchdog offering "Force close"
/// while the save is still running.
fn save_file(
    doc: &Document,
    path: &str,
    settings: &ExportSettings,
    ctl: &photocraft_ui_egui::jobs_ui::SaveCtl,
) -> Result<Vec<String>, String> {
    ctl.progress(0.0, "Encoding");
    let opts = export_options(settings);
    let r = photocraft_io::export(doc, path, &opts).map_err(|e| e.to_string())?;
    // Past this point the save can no longer be cancelled, or the target would be left half-written.
    ctl.commit()?;
    ctl.progress(0.0, "Writing");
    photocraft_format::atomic_write(Path::new(path), &r.bytes).map_err(|e| e.to_string())?;
    Ok(r.warnings)
}

/// Whether `a` and `b` reach the same file: the same device and inode on Unix, the same final path
/// on Windows (where it holds the name's letter case as stored). False when either can't be read.
///
/// Copied from `apps/photocraft/src/services.rs` (the same helper the desktop shell passes as
/// `Services::same_file`).
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        }
    }
}

/// Whether `a` and `b` name one entry in one folder: `same_file` finds they reach the same file
/// in the same folder, and the folder doesn't list both names. Another spelling of a name on a
/// file system that ignores letter case is the same entry; a hard link is another entry, which a
/// save replaces while the first name keeps the old file. False when the folder can't be read.
fn same_entry(a: &Path, b: &Path, same_file: impl Fn(&Path, &Path) -> bool) -> bool {
    let folder = |p: &Path| p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")).to_path_buf();
    if !same_file(a, b) || !same_file(&folder(a), &folder(b)) {
        return false;
    }
    let (Some(x), Some(y)) = (a.file_name(), b.file_name()) else { return false };
    if x == y {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(folder(a)) else { return false };
    let listed: Vec<_> = entries.filter_map(|e| e.ok().map(|e| e.file_name())).collect();
    !(listed.iter().any(|n| n == x) && listed.iter().any(|n| n == y))
}

/// The platform-neutral half of the desktop `services::native()`, plus the file service and
/// settings store the 0.24.6 shell needs.
///
/// Everything omitted here is omitted deliberately — see the crate docs. The
/// codecs are wired identically, so opening and exporting real files works.
type SharedRecovery = Rc<RefCell<Option<photocraft_format::RecoveryStore>>>;

fn with_store<R>(store: &SharedRecovery, f: impl FnOnce(&mut photocraft_format::RecoveryStore) -> R) -> Result<R, String> {
    let mut slot = store.try_borrow_mut().map_err(|_| "crash recovery is busy".to_string())?;
    Ok(f(slot.as_mut().ok_or("no config directory")?))
}

fn recovery_services(dir: Option<PathBuf>) -> Services {
    let recover_dir = dir.clone();
    let store: SharedRecovery = Rc::new(RefCell::new(dir.map(photocraft_format::RecoveryStore::new)));
    let (s1, s2, s4, s5) = (store.clone(), store.clone(), store.clone(), store.clone());
    Services {
        autosave: Some(Box::new(move |doc: &Arc<photocraft_doc::Document>, revision: u64, path: Option<&str>| {
            with_store(&s1, |s| s.autosave_checked(doc, revision, path.map(str::to_string)))?
        })),
        autosave_results: Some(Box::new(move || with_store(&s4, |s| s.take_completed()).unwrap_or_default())),
        flush_autosaves: Some(Box::new(move || with_store(&s5, photocraft_format::RecoveryStore::flush).unwrap_or_default())),
        discard_autosave: Some(Box::new(move |id: u64| {
            let _ = with_store(&s2, |s| s.discard(id));
        })),
        recover: Some(Box::new(move || {
            let Some(dir) = recover_dir.as_ref() else { return Vec::new() };
            photocraft_format::list_recovery(dir)
                .into_iter()
                .map(|e| Recoverable {
                    key: e.info.key.clone(),
                    name: e.info.document_name.clone(),
                    path: e.info.original_path.clone(),
                    load: Box::new(move || photocraft_format::recover(&e).map_err(|e| e.to_string())),
                })
                .collect()
        })),
        adopt_autosave: Some(Box::new(move |id: u64, key: &str| {
            let _ = with_store(&store, |s| s.adopt(id, key));
        })),
        ..Default::default()
    }
}

fn android_services(data_dir: &Path) -> Services {
    let mut services = Services {
        import: Some(Box::new(
            |name: &str, bytes: &[u8], opts: &photocraft_io::ImportOptions| {
                photocraft_io::import_with_options(name, bytes, opts)
                    .map(|r| (r.document, r.warnings))
                    .map_err(|e| e.to_string())
            },
        )),
        export: Some(Box::new(
            |doc: &Document, path: &str, settings: &ExportSettings| {
                let opts = export_options(settings);
                photocraft_io::export(doc, path, &opts)
                    .map(|r| (r.bytes, r.warnings))
                    .map_err(|e| e.to_string())
            },
        )),
        // The worker-thread save. Required once `background_jobs` is on: `write_document` uses
        // this when it is present and otherwise falls back to `export` + `write` *on the event
        // loop*, which is what produced the watchdog's "Force close" offer mid-save.
        save_file: Some(std::sync::Arc::new(save_file)),
        // The host file service: the in-app picker replaces rfd's dialogs (src/files.rs).
        files: Some(Arc::new(files::AndroidFiles::new())),
        // The preferences store in the app's private folder; `store_options` migrates the old
        // `preferences.json` on first run.
        settings: Some(craft::settings::SettingsStore::open_with(photocraft_engine::prefs::store_options(Some(data_dir)))),
        write: Some(Box::new(|path: &str, bytes: &[u8]| {
            photocraft_format::atomic_write(Path::new(path), bytes).map_err(|e| e.to_string())
        })),
        // A new file written by an export: never replace an entry that appeared since the picker
        // answered (the desktop service publishes through the same function).
        write_new: Some(Box::new(|path: &str, bytes: &[u8]| {
            photocraft_format::write_export_noreplace(Path::new(path), bytes).map_err(|e| format!("{path}: {e}"))
        })),
        // Save checks whether the file on disk changed since the last save.
        file_stamp: Some(Box::new(|path: &str| {
            // Follows a symlink, as Save writes through it to the file it points at.
            let meta = std::fs::metadata(path).ok()?;
            Some(FileStamp { len: meta.len(), modified: meta.modified().ok() })
        })),
        // Two names for one file (letter case, or the same entry spelled two ways).
        same_file: Some(Box::new(|a: &str, b: &str| same_entry(Path::new(a), Path::new(b), same_file))),
        ..Default::default()
    };
    let recovery = recovery_services(Some(data_dir.to_path_buf()));
    services.autosave = recovery.autosave;
    services.autosave_results = recovery.autosave_results;
    services.flush_autosaves = recovery.flush_autosaves;
    services.discard_autosave = recovery.discard_autosave;
    services.recover = recovery.recover;
    services.adopt_autosave = recovery.adopt_autosave;
    services
}

/// A minimal file logger, so a sideloaded APK leaves a readable trace.
///
/// `logcat` is only reachable over adb; a file in the app's own data directory
/// can be pulled with any file manager, which is what a sideloaded build needs.
struct FileLogger {
    sink: Mutex<Option<std::fs::File>>,
}

impl log::Log for FileLogger {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        if let Ok(mut guard) = self.sink.lock() {
            if let Some(f) = guard.as_mut() {
                use std::io::Write;
                let _ = writeln!(f, "[{}] {} {}", record.level(), record.target(), record.args());
            }
        }
    }
    fn flush(&self) {}
}

static LOGGER: OnceLock<FileLogger> = OnceLock::new();

fn init_logging(dir: &Path) {
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("photocraft.log"))
    else {
        return;
    };
    let logger = LOGGER.get_or_init(|| FileLogger {
        sink: Mutex::new(None),
    });
    if let Ok(mut guard) = logger.sink.lock() {
        *guard = Some(file);
    }
    if log::set_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Info);
    }
}

/// The Android entry point.
///
/// `android-activity` spawns a dedicated thread for this and calls it with the
/// activity handle; `#[unsafe(no_mangle)]` with the Rust ABI is the required
/// shape (edition 2024 requires the `unsafe(..)` wrapper around `no_mangle`).
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(app: winit::platform::android::activity::AndroidApp) {
    let data_dir = app
        .internal_data_path()
        .unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&data_dir);
    let _ = DATA_DIR.set(data_dir.clone());
    // The system clipboard goes through the same Activity handle as the rest of the
    // platform (see `clipboard`).
    clipboard::install(&app);
    intents::install(&app);
    // The app's external files directory: always readable and writable with no
    // permission, so the picker can fall back to it for both open and save.
    if let Some(ext) = app.external_data_path() {
        let _ = std::fs::create_dir_all(&ext);
        let _ = file_picker::EXT_DIR.set(ext);
    }
    init_logging(&data_dir);
    log::info!(
        "PhotoCraft {} starting on Android; data dir {}",
        photocraft_engine::build_info::long_version(),
        data_dir.display()
    );

    // Before the window opens: the font scan is one-shot and the first one to run wins, so the
    // app's own Fonts folder has to be registered here or it is never seen (`file_picker`).
    file_picker::register_fonts();

    let mut options = eframe::NativeOptions::default();
    // Required on Android: eframe hands this to
    // `EventLoopBuilderExtAndroid::with_android_app` and errors without it.
    options.android_app = Some(app);

    let result = eframe::run_native(
        "PhotoCraft",
        options,
        Box::new(|cc| {
            let mut services = android_services(&data_dir);

            // The one install of the craft runtime must see every pass from the first (R71); the
            // app then runs on that context. Android has no desktop frame, so the platform frame
            // is `Native` (the app's own title bar is not drawn here, as on Linux without
            // integration); `DesktopKind::Other` is the non-Linux default in
            // `window_policy::decide_for`.
            PhotocraftApp::setup_window(
                &cc.egui_ctx,
                Default::default(),
                Decision {
                    frame: Frame::Native,
                    overridden: None,
                    desktop: Desktop { kind: DesktopKind::Other, ssd: None, gtk_theme: None, icon_theme: None },
                },
                Some(&data_dir),
            );
            let mut app = PhotocraftApp::with_context(cc.egui_ctx.clone(), Session::new(), services);
            // The shared suite theme folder (`open_suite`) is a desktop convention: on Android
            // `dirs::config_local_dir` has no meaningful folder, so the app keeps its in-memory
            // suite and the default theme.
            //
            // Long commands and file opens as background jobs with progress and Cancel (#210).
            //
            // The desktop turns this on and the default is OFF — "tests and scripts rely on" the
            // inline path. Leaving it unset ran every long operation inline on the event-loop
            // thread: the loop stopped draining input, and Android's watchdog offered "Force
            // close" after ~5s while the work carried on and finished anyway, which is exactly the
            // ANR the tablet showed. With this on, `write_document` also uses `Services::save_file`
            // (worker thread) instead of `export` + `write` here — both halves are needed.
            app.background_jobs = true;
            // Put the canvas on the GPU when the device gave us a wgpu device;
            // otherwise the engine's CPU compositor carries it.
            if let Some(rs) = cc.wgpu_render_state.clone() {
                log::info!("wgpu adapter: {:?}", rs.adapter.get_info());
                app.set_wgpu(rs);
            } else {
                log::warn!("no wgpu render state; the canvas will composite on the CPU");
            }
            Ok(Box::new(Shell { inner: app, modifiers: modifiers::Tracked::default(), touch: touch_scroll::TouchScroll::default(), pending_launch: intents::launch() }))
        }),
    );

    match result {
        Ok(()) => {
            log::info!("PhotoCraft closed; ending the process");
            log::logger().flush();
            // The native thread returning leaves the Activity (and the process) alive: the
            // window is gone but the Android process keeps running with no UI, so the app cannot
            // be reopened until it is cleared from Recents. The previous port ended the process
            // from its `Services::quit`; 0.24.6 routes every close through
            // `ViewportCommand::Close` → eframe's `save_and_destroy()` (which runs `on_exit`)
            // → `event_loop.exit()` → `run_native` returning `Ok(())`, so this is the one place
            // left to end it. `android-activity` docs advise against exiting the process from
            // `android_main`, but that is what the earlier Android releases of this port did and
            // it is the only way to finish a close on NativeActivity.
            std::process::exit(0);
        }
        Err(e) => log::error!("PhotoCraft failed to run: {e}"),
    }
}

/// Wraps the real app so the file picker can draw on top of it and sees the platform input the
/// Android backend does not report.
///
/// The same shape as the web build's `WebShell` (`apps/photocraft-web/src/web.rs`):
/// `PhotocraftApp` stays untouched, and the platform-specific layer hangs off the
/// outside. Every trait method is forwarded, so the app sees no difference.
struct Shell {
    inner: Box<PhotocraftApp>,
    /// Modifier keys folded back into the frame's events; Android reports none (see `modifiers`).
    modifiers: modifiers::Tracked,
    touch: touch_scroll::TouchScroll,
    pending_launch: Option<intents::LaunchIntent>,
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(launch) = self.pending_launch.take() {
            match launch {
                intents::LaunchIntent::OpenFile(path) => { let _ = self.inner.open_path(path.to_string_lossy().as_ref()); }
                intents::LaunchIntent::ImportText(text) => {
                    let path = std::env::temp_dir().join("shared.txt");
                    if std::fs::write(&path, text).is_ok() { let _ = self.inner.open_path(path.to_string_lossy().as_ref()); }
                }
            }
        }
        eframe::App::logic(&mut *self.inner, ctx, frame);
    }

    /// Forwarded because `PhotocraftApp` implements it and it is not just cosmetic:
    /// it runs `shortcuts::clipboard_keys` and appends `take_synthetic_step()` to the
    /// frame's events. Dropping it silently loses both — the same gap the VectorCraft
    /// port had to fix.
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Before the app's own hook, so it sees the frame a desktop backend would have
        // produced. Android's winit never sends `ModifiersChanged`, so without this every
        // Ctrl shortcut, Shift+click and Alt keytip is dead (see `modifiers`).
        for event in &mut raw.events {
            if let egui::Event::Key { key, .. } = event
                && *key == egui::Key::BrowserBack
            {
                *key = egui::Key::Escape;
            }
        }
        let modifiers = self.modifiers.apply(raw);
        // Then the touches: winit's Android backend has no mouse, so a two-finger drag becomes a
        // wheel here (see `touch_scroll`).
        self.touch.apply(raw, modifiers);
        // Then the clipboard keys: egui-winit could not turn them into Copy/Cut/Paste
        // because the backend never reports Modifiers, so they are still ordinary key
        // presses here (see `clipboard::shortcuts`).
        clipboard::shortcuts(raw);
        eframe::App::raw_input_hook(&mut *self.inner, ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut *self.inner, ui, frame);
        // After the app, so the picker floats above the editor.
        file_picker::draw(ui.ctx());
        // After the app: this is the one place that sees egui's CopyText before egui-winit
        // consumes it, and puts it on the system clipboard (see `clipboard::publish`).
        clipboard::publish(ui.ctx());
    }

    /// Forwarded for 0.24.6: `on_exit` flushes tool memory and window placements and runs the
    /// app's `at_exit` hook. It runs inside eframe's `save_and_destroy()` when the close
    /// request is accepted, before `run_native` returns.
    fn on_exit(&mut self) {
        eframe::App::on_exit(&mut *self.inner);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::App::save(&mut *self.inner, storage);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        eframe::App::clear_color(&*self.inner, visuals)
    }

    fn persist_egui_memory(&self) -> bool {
        eframe::App::persist_egui_memory(&*self.inner)
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        eframe::App::auto_save_interval(&*self.inner)
    }
}
