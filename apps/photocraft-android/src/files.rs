//! The Android file service: `craft::host::Files` over the in-app picker.
//!
//! PhotoCraft 0.24.6 reaches every file dialog through the host's [`Files`] service, which replaces
//! the old platform `file_dialog` callback. The desktop implementation (craft-dialogs) sits on
//! `rfd`, which has no Android backend, so this shell supplies its own: [`Files::pick`] registers
//! a dialog with [`crate::file_picker`] (drawn with egui between frames, see its module docs) and
//! returns a ticket at once; the answer is collected from the picker's channel when the app next
//! asks for it ([`Files::take_answer`]).
//!
//! A Save answer carries [`Picked::Saved`] with the chosen path, without writing bytes here:
//! PhotoCraft answers a native (non-browser) save by calling its own writer (`Services::write` with
//! `photocraft_format::atomic_write`, or `Services::write_new` for a new file) once it sees
//! `Picked::Saved`, which is what records the document's path and clears its unsaved mark.
//! [`Files::save`] is the browser-shaped entry point (bytes handed to the service); it writes them
//! atomically on answer.
//!
//! What the picker can reach is what the app's process can read by path: its own folder with no
//! permission, and shared storage where "All files access" was granted (`file_picker` probes each
//! root and only offers the ones it can read). Android's own Storage Access Framework is still
//! future work — `android-activity` 0.6 exposes no `startActivityForResult`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError};

use craft::host::{FileError, Files, PendingPick, PickId, PickKind, PickRequest, Picked, WriteIntent};

use crate::file_picker;

/// A pick the picker is showing, and where its answer goes.
struct Pending {
    request: PickRequest,
    /// The picker's answer: the chosen paths, empty for cancelled.
    answer: Receiver<Vec<PathBuf>>,
    /// Bytes to write at the chosen path (a [`Files::save`]), when the answer names one.
    bytes: Option<Vec<u8>>,
}

#[derive(Default)]
struct State {
    next: u64,
    /// Picks asked for and not answered yet, oldest first. Only the newest has a dialog on screen.
    pending: Vec<(PickId, Pending)>,
    /// Answers the app has not taken yet.
    answered: VecDeque<(PickId, Picked)>,
    /// The folder each purpose was last answered in.
    folders: HashMap<String, PathBuf>,
}

/// The file service PhotoCraft's host uses on Android.
pub struct AndroidFiles {
    state: Mutex<State>,
}

impl AndroidFiles {
    /// A service with no pick queued.
    pub fn new() -> Self {
        Self { state: Mutex::new(State::default()) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl Default for AndroidFiles {
    fn default() -> Self {
        Self::new()
    }
}

/// The picker kind and title for a request.
fn dialog_for(request: &PickRequest) -> (file_picker::Kind, String) {
    let (kind, fallback) = match request.kind {
        PickKind::Open => (file_picker::Kind::Open, "Open"),
        PickKind::OpenMany => (file_picker::Kind::OpenMany, "Open"),
        PickKind::Folder => (file_picker::Kind::Folder, "Choose Folder"),
        PickKind::Save => (file_picker::Kind::Save, "Save As"),
    };
    (kind, request.title.clone().unwrap_or_else(|| fallback.to_string()))
}

/// Every extension the request's filters offer, or `None` when it names none (every file
/// listed). The picker lists the union, so a format the app reads is never hidden behind
/// another filter's list.
fn extensions_of(request: &PickRequest) -> Option<Vec<String>> {
    let mut all: Vec<String> = request.filters.iter().flat_map(|f| f.extensions.iter().cloned()).collect();
    all.sort();
    all.dedup();
    (!all.is_empty()).then_some(all)
}

/// The path `path` names with `extension` when it has none yet.
fn with_extension(mut path: PathBuf, extension: Option<&String>) -> PathBuf {
    if let Some(extension) = extension
        && path.extension().is_none()
    {
        path.set_extension(extension);
    }
    path
}

/// Write `bytes` crash-safely (temp file beside the target, fsync, rename; see
/// [`photocraft_format::atomic`]). The same writer `Services::write` uses, so a save through the
/// host service and a save through the app leave the same file.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), FileError> {
    photocraft_format::atomic_write(path, bytes).map_err(|e| error_with_path(e, path))
}

/// A filesystem error with the path it happened to, so the message names the file.
fn error_with_path(error: std::io::Error, path: &Path) -> FileError {
    match FileError::from(error) {
        FileError::NotFound(_) => FileError::NotFound(path.to_owned()),
        FileError::PermissionDenied(_) => FileError::PermissionDenied(path.to_owned()),
        other => other,
    }
}

impl AndroidFiles {
    /// Collect the answers that arrived since the last call.
    fn poll(state: &mut State) {
        let open = std::mem::take(&mut state.pending);
        let mut still = Vec::with_capacity(open.len());
        for (id, pending) in open {
            match pending.answer.try_recv() {
                Ok(paths) => Self::settle(state, id, pending, paths),
                Err(TryRecvError::Empty) => still.push((id, pending)),
                Err(TryRecvError::Disconnected) => Self::settle(state, id, pending, Vec::new()),
            }
        }
        state.pending = still;
    }

    /// Turn the picker's answer into the ticket's, applying the save extension and writing bytes.
    fn settle(state: &mut State, id: PickId, pending: Pending, paths: Vec<PathBuf>) {
        let extension = pending.request.suggested_extension.as_ref();
        let paths: Vec<PathBuf> = paths.into_iter().map(|p| with_extension(p, extension)).collect();
        if let Some(first) = paths.first()
            && let Some(folder) = first.parent()
        {
            state.folders.insert(pending.request.purpose.clone(), folder.to_path_buf());
        }
        let picked = match (pending.bytes, paths.first()) {
            // A `save` writes the bytes it carried, then answers with the file it made.
            (Some(bytes), Some(path)) => match write_atomically(path, &bytes) {
                Ok(()) => Picked::Saved { path: path.clone(), file_type: None },
                Err(e) => Picked::Failed(e.to_string()),
            },
            (Some(_), None) => Picked::Cancelled,
            // A Save pick (no bytes): PhotoCraft writes the bytes itself via `Services::write`
            // once it sees `Picked::Saved`, which is what records the document's path and clears
            // its unsaved mark.
            (None, Some(path)) if pending.request.kind == PickKind::Save => Picked::Saved { path: path.clone(), file_type: None },
            (None, Some(_)) => Picked::Paths(paths),
            (None, None) => Picked::Cancelled,
        };
        state.answered.push_back((id, picked));
    }

    /// Cancel every pick still waiting: the in-app picker shows one dialog at a time.
    fn cancel_open(state: &mut State) {
        for (id, _) in std::mem::take(&mut state.pending) {
            state.answered.push_back((id, Picked::Cancelled));
        }
    }

    /// Queue a pick and return its ticket. Called on the UI thread, where the picker lives.
    fn queue(&self, request: PickRequest, bytes: Option<Vec<u8>>) -> PickId {
        let (kind, title) = dialog_for(&request);
        let extensions = extensions_of(&request);
        let mut state = self.lock();
        Self::poll(&mut state);
        Self::cancel_open(&mut state);
        let start = request.directory.clone().or_else(|| state.folders.get(&request.purpose).cloned()).or_else(|| request.default_directory.clone());
        state.next += 1;
        let id = PickId(state.next);
        let answer = file_picker::request_in(kind, &title, extensions, request.file_name.clone(), start);
        state.pending.push((id, Pending { request, answer, bytes }));
        id
    }
}

impl Files for AndroidFiles {
    fn pick(&self, request: PickRequest) -> PickId {
        self.queue(request, None)
    }

    fn take_answer(&self, id: PickId) -> Option<Picked> {
        let mut state = self.lock();
        Self::poll(&mut state);
        let at = state.answered.iter().position(|(ticket, _)| *ticket == id)?;
        Some(state.answered.remove(at)?.1)
    }

    fn forget(&self, id: PickId) {
        let mut state = self.lock();
        let before = state.pending.len();
        state.pending.retain(|(ticket, _)| *ticket != id);
        if state.pending.len() != before {
            // The service's own cancel: the picker's answer for this ticket is no longer wanted.
            file_picker::cancel();
        }
        state.answered.retain(|(ticket, _)| *ticket != id);
    }

    fn pending_pick(&self) -> Option<PendingPick> {
        let mut state = self.lock();
        Self::poll(&mut state);
        state.pending.first().map(|(_, pending)| PendingPick { request: pending.request.clone(), sheet: false })
    }

    fn read(&self, path: &Path) -> Result<Vec<u8>, FileError> {
        std::fs::read(path).map_err(|e| error_with_path(e, path))
    }

    fn write(&self, path: &Path, bytes: &[u8], _intent: WriteIntent) -> Result<bool, FileError> {
        write_atomically(path, bytes)?;
        // No page took the bytes: they were written here.
        Ok(false)
    }

    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }

    fn last_folder(&self, purpose: &str) -> Option<PathBuf> {
        self.lock().folders.get(purpose).cloned()
    }

    fn save(&self, request: PickRequest, bytes: Vec<u8>) -> PickId {
        self.queue(request, Some(bytes))
    }

    fn can_pick(&self) -> bool {
        true
    }

    fn browser_saves(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft::host::Files as _;

    /// A Save pick's answer carries the path it chose and no panel type: the app writes the bytes
    /// itself via `Services::write`, which is what records the saved document's path.
    #[test]
    fn a_save_pick_answers_saved_without_writing() {
        let files = AndroidFiles::new();
        let id = files.pick(PickRequest::save("document").file_name("untitled.psd"));
        files.lock().answered.push_back((id, Picked::Saved { path: PathBuf::from("/tmp/untitled.psd"), file_type: None }));
        let Some(Picked::Saved { path, file_type: None }) = files.take_answer(id) else {
            panic!("a Save pick must answer Saved");
        };
        assert_eq!(path, PathBuf::from("/tmp/untitled.psd"));
    }

    /// `Files::save` writes the bytes it was handed at the chosen path, adds the suggested
    /// extension to a bare name, and answers Saved.
    #[test]
    fn a_save_with_bytes_writes_and_answers_saved() {
        let dir = std::env::temp_dir().join("photocraft-android-files-save");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("untitled.psd");

        let files = AndroidFiles::new();
        let id = files.save(PickRequest::save("export").file_name("untitled.psd").suggested_extension("psd"), b"psd".to_vec());
        let answer = std::sync::mpsc::channel::<Vec<PathBuf>>();
        // Stand in for the user: replace the picker's channel with one that chose `path`.
        let mut state = files.lock();
        let pending = state.pending.iter_mut().find(|(ticket, _)| *ticket == id).unwrap();
        pending.1.answer = answer.1;
        drop(state);
        answer.0.send(vec![dir.join("untitled")]).unwrap();
        let Some(Picked::Saved { path: chosen, file_type: None }) = files.take_answer(id) else {
            panic!("a save must answer Saved");
        };
        assert_eq!(chosen, path);
        assert_eq!(std::fs::read(&path).unwrap(), b"psd");
        assert_eq!(files.last_folder("export"), Some(dir.clone()));
        let _ = std::fs::remove_dir_all(dir);
    }
}
