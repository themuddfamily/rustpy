//! Checked workspace lifetime and narrow persistence of this window's changes.
use super::*;
use crate::a11y::DialogWindow;
use rustpy_settings::{
    WorkspaceBreakpoints, WorkspaceLegacyRoots, WorkspacePatch, WorkspaceSession,
    WorkspaceSessionLease, WorkspaceSnapshot, WorkspaceStore,
};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub(super) struct WorkspaceClient {
    store: WorkspaceStore,
    baseline: Option<WorkspaceSnapshot>,
    shared_baseline: Option<WorkspaceSnapshot>,
    full_baseline: Option<WorkspaceSnapshot>,
    reference: Workspace,
    pub(super) pending: WorkspacePatch,
    /// Shared with a background commit while it runs.
    lease: Option<Arc<WorkspaceSessionLease>>,
    pub(super) error: Option<String>,
    discarded: bool,
    /// The background commit of a periodic save, at most one at a time.
    writer: Option<BackgroundCommit>,
    /// The newest periodic save requested while `writer` runs; it replaces
    /// older requests and starts when `writer` has been applied.
    queued: Option<Workspace>,
}
/// A session commit running on a background task. The UI thread applies its
/// result exactly as a synchronous commit would have (see `finish_session`).
struct BackgroundCommit {
    desired: Workspace,
    task: rustpy_core::TaskHandle<WorkspaceSnapshot>,
}
/// How long a synchronous save, project switch or exit waits for a
/// background commit before reporting the workspace as busy.
const BACKGROUND_COMMIT_WAIT: std::time::Duration = std::time::Duration::from_secs(10);

/// Every workspace commit of this window goes through here, on whichever
/// thread performs it.
fn commit_to_store(
    store: &WorkspaceStore,
    baseline: &WorkspaceSnapshot,
    patch: &WorkspacePatch,
    lease: Option<&WorkspaceSessionLease>,
) -> Result<WorkspaceSnapshot, String> {
    #[cfg(test)]
    commit_hooks::before_commit(store.project())?;
    store
        .commit(baseline, patch, lease)
        .map_err(|e| e.to_string())
}

/// Test hooks keyed by project root: observe (and slow down or fail) the
/// commits of one test's workspace without affecting other tests.
#[cfg(test)]
pub(super) mod commit_hooks {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex};
    type Hook = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;
    static HOOKS: Mutex<Option<HashMap<PathBuf, Hook>>> = Mutex::new(None);
    pub(in crate::app) fn install(
        root: &Path,
        hook: impl Fn() -> Result<(), String> + Send + Sync + 'static,
    ) {
        HOOKS
            .lock()
            .unwrap()
            .get_or_insert_with(HashMap::new)
            .insert(rustpy_core::vfs::normalize_path(root), Arc::new(hook));
    }
    pub(super) fn before_commit(root: &Path) -> Result<(), String> {
        let hook = HOOKS
            .lock()
            .unwrap()
            .as_ref()
            .and_then(|hooks| hooks.get(root).cloned());
        hook.map_or(Ok(()), |hook| hook())
    }
}
#[derive(Clone)]
pub(super) enum WorkspaceTransition {
    Switch(PathBuf),
    Close,
    Exit,
    NewWindow(PathBuf),
}
impl WorkspaceClient {
    pub(super) fn open(root: &Path) -> Self {
        let store = WorkspaceStore::new(root);
        let (baseline, reference, mut error) = match store.load() {
            Ok(snapshot) => {
                let ws = snapshot.workspace().clone();
                (Some(snapshot), ws, None)
            }
            Err(error) => (None, Workspace::default(), Some(error.to_string())),
        };
        let lease = if baseline.is_some() {
            match store.try_acquire_session() {
                Ok(lease) => lease,
                Err(e) => {
                    error = Some(e.to_string());
                    None
                }
            }
        } else {
            None
        };
        Self {
            store,
            shared_baseline: baseline.clone(),
            full_baseline: baseline.clone(),
            baseline,
            reference,
            pending: WorkspacePatch::default(),
            lease: lease.map(Arc::new),
            error,
            discarded: false,
            writer: None,
            queued: None,
        }
    }
    pub(super) fn open_checked(root: &Path) -> Result<Self, String> {
        let client = Self::open(root);
        if let Some(error) = &client.error {
            return Err(error.clone());
        }
        if client.baseline.is_none() || client.lease.is_none() {
            return Err("Another window owns this project's workspace session".into());
        }
        client.validate_checked()?;
        Ok(client)
    }

    pub(super) fn validate_checked(&self) -> Result<(), String> {
        let baseline = self
            .baseline
            .as_ref()
            .ok_or("Missing prepared workspace baseline")?;
        let lease = self
            .lease
            .as_ref()
            .ok_or("Missing prepared workspace ownership")?;
        self.store
            .validate_session(lease)
            .map_err(|error| error.to_string())?;
        let current = self.store.load().map_err(|error| error.to_string())?;
        if current.revision() != baseline.revision() {
            return Err("Workspace changed after startup preparation".into());
        }
        Ok(())
    }

    pub(super) fn quit_clean_provisional(&self) -> bool {
        self.baseline.is_none()
            && self.pending.file_encodings.is_empty()
            && self.pending.interpreter.is_none()
            && self.pending.startup_tasks.is_empty()
            && self.pending.bookmarks.is_empty()
            && self.pending.bookmark_lists.is_none()
            && self.pending.breakpoints.is_none()
            && self.pending.watches.is_none()
            && self.pending.legacy_roots.is_none()
    }
    pub(super) fn quit_guard_state(&self) -> String {
        format!(
            "{:?}",
            (
                self.store.project(),
                &self.baseline,
                &self.shared_baseline,
                &self.full_baseline,
                &self.reference,
                &self.pending,
                &self.lease,
                self.lease.as_ref().map(Arc::as_ptr),
                &self.error,
                self.discarded,
                self.writer.as_ref().map(|w| &w.desired),
                &self.queued
            )
        )
    }
    #[cfg(test)]
    pub(super) fn session_lease_identity(&self) -> Option<*const WorkspaceSessionLease> {
        self.lease.as_ref().map(Arc::as_ptr)
    }
    pub(super) fn recover_baseline(&mut self) -> Result<(), String> {
        if self.baseline.is_none() {
            let snapshot = self.store.load().map_err(|e| e.to_string())?;
            self.reference.file_encodings = snapshot.workspace().file_encodings.clone();
            self.shared_baseline = Some(snapshot.clone());
            self.full_baseline = Some(snapshot.clone());
            self.baseline = Some(snapshot);
            self.lease = self
                .store
                .try_acquire_session()
                .map_err(|e| e.to_string())?
                .map(Arc::new);
        }
        Ok(())
    }
    pub(super) fn effective(&self) -> Workspace {
        let mut ws = self
            .baseline
            .as_ref()
            .map(|s| s.workspace().clone())
            .unwrap_or_else(|| self.reference.clone());
        if let Some(interpreter) = &self.pending.interpreter {
            ws.interpreter = interpreter.clone();
        }
        if let Some(names) = &self.pending.bookmark_lists {
            ws.bookmark_lists = names.clone();
        }
        if let Some(watches) = &self.pending.watches {
            ws.watches = watches.clone();
        }
        for (name, selected) in &self.pending.startup_tasks {
            if *selected {
                if !ws.startup_tasks.contains(name) {
                    ws.startup_tasks.push(name.clone());
                }
            } else {
                ws.startup_tasks.retain(|item| item != name);
            }
        }
        ws
    }
    /// Synchronous commit: transitions, explicit choices and exit. A periodic
    /// save still running in the background is applied first, and a queued one
    /// is superseded by `desired`.
    pub(super) fn commit(&mut self, desired: &Workspace, session: bool) -> Result<(), String> {
        if let Err(error) = self.flush_background(BACKGROUND_COMMIT_WAIT) {
            if self.writer.is_some() {
                return Err(error);
            }
        }
        if session {
            self.queued = None;
        }
        if self.discarded {
            self.reference = desired.clone();
            return Ok(());
        }
        self.compute_pending(desired, session);
        if self.baseline.is_none() {
            return Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Workspace has no writable baseline".into()));
        }
        let shared = self.shared_patch();
        if !shared.file_encodings.is_empty()
            || shared.interpreter.is_some()
            || !shared.startup_tasks.is_empty()
        {
            let snapshot = commit_to_store(
                &self.store,
                self.shared_baseline.as_ref().unwrap(),
                &shared,
                None,
            )?;
            self.shared_baseline = Some(snapshot.clone());
            self.baseline = Some(snapshot);
            self.reference.file_encodings = desired.file_encodings.clone();
            self.pending.file_encodings.clear();
            self.pending.interpreter = None;
            self.pending.startup_tasks.clear();
        }
        if session {
            if let Some(full) = self.full_patch() {
                let snapshot = commit_to_store(
                    &self.store,
                    self.full_baseline.as_ref().unwrap(),
                    &full,
                    self.lease.as_deref(),
                )?;
                self.finish_session(desired, Some(snapshot));
            } else {
                self.finish_session(desired, None);
            }
        }
        self.error = None;
        Ok(())
    }

    /// Periodic save of the whole workspace: the store is written on a
    /// background task, never on the calling thread. While one commit runs,
    /// newer requests replace each other and the last one follows it.
    /// Changes shared with other windows (codec, interpreter and startup task
    /// choices) are rare explicit actions and still commit synchronously.
    pub(super) fn commit_in_background(&mut self, desired: Workspace) -> Result<(), String> {
        if self.writer.is_some() {
            self.queued = Some(desired);
            return Ok(());
        }
        if self.discarded {
            self.reference = desired;
            return Ok(());
        }
        self.compute_pending(&desired, true);
        if self.baseline.is_none() {
            return Err(self
                .error
                .clone()
                .unwrap_or_else(|| "Workspace has no writable baseline".into()));
        }
        let shared = self.shared_patch();
        if !shared.file_encodings.is_empty()
            || shared.interpreter.is_some()
            || !shared.startup_tasks.is_empty()
        {
            return self.commit(&desired, true);
        }
        let Some(full) = self.full_patch() else {
            self.finish_session(&desired, None);
            self.error = None;
            return Ok(());
        };
        let store = self.store.clone();
        let baseline = self.full_baseline.clone().unwrap();
        let lease = self.lease.clone();
        let task = rustpy_core::TaskManager::global()
            .task("Saving the workspace")
            .hidden()
            .cancellable(false)
            .spawn(move |_| {
                commit_to_store(&store, &baseline, &full, lease.as_deref())
                    .map_err(rustpy_core::TaskError::Failed)
            });
        self.writer = Some(BackgroundCommit { desired, task });
        Ok(())
    }

    /// Applies a finished background commit, then starts the queued request.
    /// Returns the commit's error, which is also kept in `error`.
    pub(super) fn poll_background(&mut self) -> Result<(), String> {
        if let Some(writer) = &mut self.writer {
            let Some(result) = writer.task.try_result() else {
                return Ok(());
            };
            self.apply_background(result)?;
        }
        match self.queued.take() {
            Some(desired) => self.commit_in_background(desired),
            None => Ok(()),
        }
    }

    /// Waits up to `timeout` for a running background commit and applies it.
    /// A queued request is left for the caller (a synchronous commit replaces
    /// it). Err when the commit failed, or is still running at the deadline.
    pub(super) fn flush_background(&mut self, timeout: std::time::Duration) -> Result<(), String> {
        let Some(writer) = &mut self.writer else {
            return Ok(());
        };
        match writer.task.wait_timeout(timeout) {
            Some(result) => self.apply_background(result),
            None => Err("The workspace is still being saved in the background".into()),
        }
    }

    #[cfg(test)]
    pub(super) fn background_pending(&self) -> bool {
        self.writer.is_some() || self.queued.is_some()
    }

    fn apply_background(
        &mut self,
        result: rustpy_core::TaskResult<WorkspaceSnapshot>,
    ) -> Result<(), String> {
        let writer = self.writer.take().expect("a background commit");
        match result {
            Ok(snapshot) => {
                self.finish_session(&writer.desired, Some(snapshot));
                self.error = None;
                Ok(())
            }
            Err(error) => {
                // As after a failed synchronous commit: the pending changes and
                // the acknowledged state stay, so the next save retries them.
                let error = match error {
                    rustpy_core::TaskError::Failed(error) => error,
                    rustpy_core::TaskError::Cancelled => "Workspace save was cancelled".into(),
                };
                self.queued = None;
                self.error = Some(error.clone());
                Err(error)
            }
        }
    }

    /// Records which differences from this window's own acknowledged UI state
    /// are edits to publish.
    fn compute_pending(&mut self, desired: &Workspace, session: bool) {
        // Only differences from this window's own acknowledged UI state are edits.
        let before: BTreeMap<_, _> = self
            .reference
            .file_encodings
            .iter()
            .map(|e| (e.path.clone(), e.encoding.clone()))
            .collect();
        let after: BTreeMap<_, _> = desired
            .file_encodings
            .iter()
            .map(|e| (e.path.clone(), e.encoding.clone()))
            .collect();
        self.pending.file_encodings.clear();
        for key in before.keys().chain(after.keys()) {
            if before.get(key) != after.get(key) {
                self.pending
                    .file_encodings
                    .insert(key.clone(), after.get(key).cloned());
            }
        }
        if session {
            self.pending.bookmarks.clear();
            self.pending.bookmark_lists = None;
            self.pending.breakpoints = None;
            self.pending.watches = None;
            self.pending.legacy_roots = None;
            self.pending.session = None;
            if desired.bookmark_lists != self.reference.bookmark_lists {
                self.pending.bookmark_lists = Some(desired.bookmark_lists.clone());
            }
            let before: BTreeMap<_, _> = self
                .reference
                .bookmarks
                .iter()
                .map(|b| ((b.path.clone(), b.line), b.clone()))
                .collect();
            let after: BTreeMap<_, _> = desired
                .bookmarks
                .iter()
                .map(|b| ((b.path.clone(), b.line), b.clone()))
                .collect();
            for key in before.keys().chain(after.keys()) {
                if before.get(key) != after.get(key) {
                    self.pending
                        .bookmarks
                        .insert(key.clone(), after.get(key).cloned());
                }
            }
            if WorkspaceBreakpoints::from_workspace(desired)
                != WorkspaceBreakpoints::from_workspace(&self.reference)
            {
                self.pending.breakpoints = Some(WorkspaceBreakpoints::from_workspace(desired));
            }
            if desired.watches != self.reference.watches {
                self.pending.watches = Some(desired.watches.clone());
            }
            if path_set(&desired.source_roots) != path_set(&self.reference.source_roots)
                || path_set(&desired.excluded_dirs) != path_set(&self.reference.excluded_dirs)
            {
                self.pending.legacy_roots = Some(WorkspaceLegacyRoots {
                    source_roots: desired.source_roots.clone(),
                    excluded_dirs: desired.excluded_dirs.clone(),
                });
            }
            if self.lease.is_some()
                && WorkspaceSession::from_workspace(desired)
                    != WorkspaceSession::from_workspace(&self.reference)
            {
                self.pending.session = Some(WorkspaceSession::from_workspace(desired));
            }
        }
    }

    fn shared_patch(&self) -> WorkspacePatch {
        WorkspacePatch {
            file_encodings: self.pending.file_encodings.clone(),
            interpreter: self.pending.interpreter.clone(),
            startup_tasks: self.pending.startup_tasks.clone(),
            ..Default::default()
        }
    }

    /// The window-owned part of the workspace; None when nothing changed.
    fn full_patch(&self) -> Option<WorkspacePatch> {
        let full = WorkspacePatch {
            bookmarks: self.pending.bookmarks.clone(),
            bookmark_lists: self.pending.bookmark_lists.clone(),
            breakpoints: self.pending.breakpoints.clone(),
            watches: self.pending.watches.clone(),
            legacy_roots: self.pending.legacy_roots.clone(),
            session: self.pending.session.clone(),
            ..Default::default()
        };
        (full.bookmark_lists.is_some()
            || !full.bookmarks.is_empty()
            || full.breakpoints.is_some()
            || full.watches.is_some()
            || full.legacy_roots.is_some()
            || full.session.is_some())
        .then_some(full)
    }

    /// The window-owned part of `desired` is acknowledged (and on disk as
    /// `snapshot` when anything was written).
    fn finish_session(&mut self, desired: &Workspace, snapshot: Option<WorkspaceSnapshot>) {
        if let Some(snapshot) = snapshot {
            self.full_baseline = Some(snapshot.clone());
            self.baseline = Some(snapshot);
        }
        self.reference = desired.clone();
        self.pending.bookmarks.clear();
        self.pending.bookmark_lists = None;
        self.pending.breakpoints = None;
        self.pending.watches = None;
        self.pending.legacy_roots = None;
        self.pending.session = None;
    }
}
impl Drop for WorkspaceClient {
    /// A replaced or closed workspace never leaves a commit running behind it
    /// (bounded wait; its lease is released only when the commit ends).
    fn drop(&mut self) {
        if self.writer.is_some() {
            let _ = self.flush_background(BACKGROUND_COMMIT_WAIT);
        }
    }
}
fn path_set(paths: &[PathBuf]) -> std::collections::BTreeSet<&PathBuf> {
    paths.iter().collect()
}
impl IdeApp {
    pub(super) fn recover_workspace_baseline(&mut self) -> Result<(), String> {
        let Some(client) = &mut self.workspace_client else {
            return Ok(());
        };
        let provisional = client.baseline.is_none();
        client.recover_baseline()?;
        if provisional {
            let mut recovered: HashMap<PathBuf, String> = client
                .reference
                .file_encodings
                .iter()
                .map(|record| (record.path.clone(), record.encoding.clone()))
                .collect();
            for (path, value) in &client.pending.file_encodings {
                if let Some(value) = value {
                    recovered.insert(path.clone(), value.clone());
                } else {
                    recovered.remove(path);
                }
            }
            if self.encoding_overrides != recovered {
                self.encoding_overrides = recovered;
                self.encoding_generation = self.encoding_generation.wrapping_add(1);
            }
        }
        Ok(())
    }
    pub(super) fn begin_workspace(&mut self, root: &Path) -> Workspace {
        self.install_workspace_client(WorkspaceClient::open(root))
    }
    pub(super) fn install_workspace_client(&mut self, mut client: WorkspaceClient) -> Workspace {
        let ws = client.effective();
        crate::breakpoints::BreakpointStore::from_workspace(&ws).write_to(&mut client.reference);
        self.workspace_client = Some(client);
        ws
    }
    pub(super) fn acknowledge_loaded_workspace_roots(&mut self) {
        if let Some(project) = &self.project {
            if rustpy_project::ProjectModel::exists(&project.root) {
                if let Some(client) = &mut self.workspace_client {
                    client.reference.source_roots.clear();
                    client.reference.excluded_dirs.clear();
                }
            }
        }
    }
    pub(super) fn effective_workspace(&self) -> Workspace {
        self.workspace_client
            .as_ref()
            .map(WorkspaceClient::effective)
            .unwrap_or_default()
    }
    pub(super) fn report_workspace_error(&mut self) {
        if let Some(error) = self.workspace_client.as_ref().and_then(|c| c.error.clone()) {
            self.notify_error("Project", "Workspace persistence failed", error);
        }
    }
    pub(super) fn commit_workspace(&mut self, desired: Workspace, session: bool) -> bool {
        let Some(client) = &mut self.workspace_client else {
            return true;
        };
        match client.commit(&desired, session) {
            Ok(()) => true,
            Err(error) => {
                client.error = Some(error);
                self.report_workspace_error();
                false
            }
        }
    }
    /// The periodic save: the workspace is captured here and written by a
    /// background task (see `WorkspaceClient::commit_in_background`).
    pub(super) fn save_workspace_in_background(&mut self) {
        let Some(desired) = self.workspace_to_save() else {
            return;
        };
        let Some(client) = &mut self.workspace_client else {
            return;
        };
        if let Err(error) = client.commit_in_background(desired) {
            client.error = Some(error);
            self.report_workspace_error();
        }
    }
    /// Applies a finished background workspace commit (each frame).
    pub(super) fn poll_workspace_writer(&mut self) {
        let Some(client) = &mut self.workspace_client else {
            return;
        };
        if let Err(error) = client.poll_background() {
            client.error = Some(error);
            self.report_workspace_error();
        }
    }
    /// Before the process ends: background workspace and settings writes
    /// reach the disk (bounded waits).
    pub(super) fn flush_background_saves(&mut self) {
        if let Some(client) = &mut self.workspace_client {
            if let Err(error) = client.flush_background(BACKGROUND_COMMIT_WAIT) {
                client.error = Some(error);
                self.report_workspace_error();
            }
        }
        Settings::flush_background_saves(BACKGROUND_COMMIT_WAIT);
    }
    pub(super) fn record_interpreter_choice(&mut self, path: &Path) {
        if let Some(client) = &mut self.workspace_client {
            let acknowledged = client
                .shared_baseline
                .as_ref()
                .and_then(|s| s.workspace().interpreter.as_deref());
            client.pending.interpreter = if acknowledged == Some(path) {
                None
            } else {
                Some(Some(path.to_path_buf()))
            };
        }
        self.persist_encoding_overrides();
    }
    pub(super) fn set_startup_task(&mut self, name: &str, selected: bool) {
        if let Some(client) = &mut self.workspace_client {
            let acknowledged = client
                .shared_baseline
                .as_ref()
                .map(|snapshot| snapshot.workspace())
                .unwrap_or(&client.reference)
                .startup_tasks
                .iter()
                .any(|task| task == name);
            if acknowledged == selected {
                client.pending.startup_tasks.remove(name);
            } else {
                client
                    .pending
                    .startup_tasks
                    .insert(name.to_owned(), selected);
            }
        }
        self.persist_encoding_overrides();
    }
    pub(super) fn workspace_transition(&mut self, transition: WorkspaceTransition) -> bool {
        let saved = self.save_workspace();
        let provisional = self.workspace_client.as_ref().is_some_and(|c| {
            c.baseline.is_none()
                && c.pending.file_encodings.is_empty()
                && c.pending.interpreter.is_none()
                && c.pending.startup_tasks.is_empty()
                && c.pending.bookmarks.is_empty()
                && c.pending.bookmark_lists.is_none()
                && c.pending.breakpoints.is_none()
                && c.pending.watches.is_none()
                && c.pending.legacy_roots.is_none()
        });
        if !self.setup_workspace_choice_pending() && (saved || provisional) {
            return true;
        }
        self.dialog = Dialog::WorkspacePersistence(transition);
        false
    }
    pub(super) fn workspace_persistence_dialog(
        &mut self,
        ctx: &egui::Context,
        transition: WorkspaceTransition,
    ) {
        let error = self
            .workspace_client
            .as_ref()
            .and_then(|c| c.error.clone())
            .or_else(|| self.setup_workspace_choice_error())
            .unwrap_or_default();
        let mut answer = None;
        let mut cancelled = false;
        egui::Window::new("Workspace changes were not saved").collapsible(false).resizable(false).show_modal(ctx, |ui| {
            ui.label(error);
            ui.label("Retry saving, discard this window's workspace changes, or keep the project open.");
            crate::theme::spacing::dialog_buttons(ui, |ui| {
                if ui.button("Retry").clicked() { answer = Some(false); }
                if ui.button("Discard Workspace Changes").clicked() { answer = Some(true); }
            });
            if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) { cancelled = true; }
        });
        if cancelled {
            self.focus_editor = true;
            return;
        }
        if let Some(discard) = answer {
            self.answer_workspace_persistence(transition, discard);
        } else {
            self.dialog = Dialog::WorkspacePersistence(transition);
        }
    }
    pub(super) fn answer_workspace_persistence(
        &mut self,
        transition: WorkspaceTransition,
        discard: bool,
    ) {
        if discard {
            if let Some(client) = &mut self.workspace_client {
                client.discarded = true;
                client.pending = WorkspacePatch::default();
            }
        }
        if discard {
            self.discard_setup_workspace_choice();
        }
        if !discard {
            if let Err(error) = self.recover_workspace_baseline() {
                if let Some(client) = &mut self.workspace_client {
                    client.error = Some(error);
                }
                self.report_workspace_error();
                self.dialog = Dialog::WorkspacePersistence(transition);
                return;
            }
        }
        if discard {
            self.save_workspace();
        }
        if discard || (self.retry_setup_workspace_choice() && self.save_workspace()) {
            let previous = self.actual_current_project_root().map(Path::to_path_buf);
            match transition {
                WorkspaceTransition::Switch(root) => self.open_project(&root),
                WorkspaceTransition::Close => self.close_project(),
                WorkspaceTransition::Exit => self.continue_exit(),
                WorkspaceTransition::NewWindow(root) => self.open_in_new_window(&root),
            }
            if discard
                && !self.exit_requested
                && self.actual_current_project_root() == previous.as_deref()
            {
                if let Some(client) = &mut self.workspace_client {
                    client.discarded = false;
                    let snapshot = client.store.load().ok();
                    client.baseline = snapshot.clone();
                    client.shared_baseline = snapshot.clone();
                    client.full_baseline = snapshot;
                }
            }
        } else {
            self.dialog = Dialog::WorkspacePersistence(transition);
        }
    }
}

#[cfg(test)]
mod bookmark_list_persistence_tests {
    use super::*;
    #[test]
    fn successful_empty_group_commit_clears_pending_and_conflict_keeps_intent() {
        let root = tempfile::tempdir().unwrap();
        let mut client = WorkspaceClient::open(root.path());
        let mut desired = client.reference.clone();
        desired.bookmark_lists = vec!["Default".into(), "Empty".into()];
        client.commit(&desired, true).unwrap();
        assert!(client.pending.bookmark_lists.is_none());
        assert_eq!(
            Workspace::load(root.path()).bookmark_lists,
            desired.bookmark_lists
        );
        let other = WorkspaceStore::new(root.path());
        let baseline = other.load().unwrap();
        other
            .commit(
                &baseline,
                &WorkspacePatch {
                    bookmark_lists: Some(vec!["Default".into(), "Other".into()]),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        desired.bookmark_lists = vec!["Default".into(), "My retained change".into()];
        assert!(client.commit(&desired, true).is_err());
        assert_eq!(
            client.pending.bookmark_lists.as_ref(),
            Some(&desired.bookmark_lists)
        );
        assert_eq!(client.effective().bookmark_lists, desired.bookmark_lists);
        assert_eq!(client.reference.bookmark_lists, ["Default", "Empty"]);
        assert_eq!(
            Workspace::load(root.path()).bookmark_lists,
            ["Default", "Other"]
        );
    }
}

#[cfg(test)]
mod background_commit_tests {
    use super::*;
    use std::sync::mpsc;
    use std::sync::Mutex;
    use std::thread::ThreadId;
    use std::time::Duration;

    const LONG: Duration = Duration::from_secs(20);

    /// Commits of `root` report their thread and wait for `release`; a
    /// release message of `false` makes that commit fail.
    fn gate(root: &Path) -> (mpsc::Sender<bool>, mpsc::Receiver<ThreadId>) {
        let (release_tx, release_rx) = mpsc::channel::<bool>();
        let (seen_tx, seen_rx) = mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        commit_hooks::install(root, move || {
            seen_tx.send(std::thread::current().id()).unwrap();
            match release_rx.lock().unwrap().recv_timeout(LONG) {
                Ok(true) => Ok(()),
                Ok(false) => Err("injected write failure".into()),
                Err(error) => Err(error.to_string()),
            }
        });
        (release_tx, seen_rx)
    }

    fn with_caret(client: &WorkspaceClient, root: &Path, line: u32) -> Workspace {
        let mut desired = client.reference.clone();
        desired.open_files = vec![rustpy_settings::OpenFileState {
            path: root.join("main.py"),
            caret_line: line,
            caret_column: 0,
            scroll_line: 0,
            pinned: false,
        }];
        desired
    }

    fn saved_caret(root: &Path) -> Option<u32> {
        Workspace::try_load(root)
            .unwrap()
            .open_files
            .first()
            .map(|file| file.caret_line)
    }

    fn settle(client: &mut WorkspaceClient) -> Result<(), String> {
        let deadline = std::time::Instant::now() + LONG;
        while client.background_pending() {
            client.flush_background(LONG)?;
            client.poll_background()?;
            assert!(std::time::Instant::now() < deadline, "writer never settled");
        }
        Ok(())
    }

    #[test]
    fn periodic_save_writes_off_the_calling_thread_in_order_and_newest_wins() {
        let root = tempfile::tempdir().unwrap();
        let (release, seen) = gate(root.path());
        let mut client = WorkspaceClient::open(root.path());
        client
            .commit_in_background(with_caret(&client, root.path(), 1))
            .unwrap();
        // The commit is held inside the store write; the caller has returned.
        let writer = seen.recv_timeout(LONG).unwrap();
        assert_ne!(writer, std::thread::current().id());
        assert_eq!(saved_caret(root.path()), None);
        // Newer saves while one runs: 2 is superseded by 3.
        client
            .commit_in_background(with_caret(&client, root.path(), 2))
            .unwrap();
        client
            .commit_in_background(with_caret(&client, root.path(), 3))
            .unwrap();
        assert!(seen.try_recv().is_err(), "one commit at a time");
        release.send(true).unwrap();
        client.flush_background(LONG).unwrap();
        assert_eq!(saved_caret(root.path()), Some(1));
        // Polling applies the result and starts the newest queued save.
        client.poll_background().unwrap();
        assert_ne!(
            seen.recv_timeout(LONG).unwrap(),
            std::thread::current().id()
        );
        release.send(true).unwrap();
        settle(&mut client).unwrap();
        assert!(
            seen.try_recv().is_err(),
            "the superseded save is never written"
        );
        assert_eq!(saved_caret(root.path()), Some(3));
        assert!(client.pending.session.is_none());
        assert_eq!(client.reference.open_files[0].caret_line, 3);
    }

    #[test]
    fn synchronous_save_waits_for_the_background_commit_and_supersedes_the_queue() {
        let root = tempfile::tempdir().unwrap();
        let (release, seen) = gate(root.path());
        let mut client = WorkspaceClient::open(root.path());
        client
            .commit_in_background(with_caret(&client, root.path(), 1))
            .unwrap();
        seen.recv_timeout(LONG).unwrap();
        client
            .commit_in_background(with_caret(&client, root.path(), 2))
            .unwrap();
        // Exit: the final state is committed after the running commit, without
        // a conflict with it, and the queued periodic save is dropped.
        release.send(true).unwrap();
        release.send(true).unwrap();
        let last = with_caret(&client, root.path(), 9);
        client.commit(&last, true).unwrap();
        assert_eq!(
            seen.recv_timeout(LONG).unwrap(),
            std::thread::current().id()
        );
        assert!(!client.background_pending());
        assert_eq!(saved_caret(root.path()), Some(9));
        assert!(client.error.is_none());
    }

    #[test]
    fn failed_background_commit_is_reported_and_retried_like_a_synchronous_one() {
        let root = tempfile::tempdir().unwrap();
        let (release, seen) = gate(root.path());
        let mut client = WorkspaceClient::open(root.path());
        let desired = with_caret(&client, root.path(), 4);
        client.commit_in_background(desired.clone()).unwrap();
        seen.recv_timeout(LONG).unwrap();
        release.send(false).unwrap();
        let error = client.flush_background(LONG).unwrap_err();
        assert!(error.contains("injected write failure"), "{error}");
        assert_eq!(client.error.as_deref(), Some(error.as_str()));
        // Nothing was acknowledged: the change is still pending and retried.
        assert!(client.pending.session.is_some());
        assert!(client.reference.open_files.is_empty());
        assert_eq!(saved_caret(root.path()), None);
        client.commit_in_background(desired).unwrap();
        seen.recv_timeout(LONG).unwrap();
        release.send(true).unwrap();
        settle(&mut client).unwrap();
        assert!(client.error.is_none());
        assert_eq!(saved_caret(root.path()), Some(4));
    }

    #[test]
    fn dropping_the_client_finishes_its_background_commit() {
        let root = tempfile::tempdir().unwrap();
        let (release, seen) = gate(root.path());
        let mut client = WorkspaceClient::open(root.path());
        client
            .commit_in_background(with_caret(&client, root.path(), 5))
            .unwrap();
        seen.recv_timeout(LONG).unwrap();
        release.send(true).unwrap();
        drop(client);
        assert_eq!(saved_caret(root.path()), Some(5));
        // The session lease went with the client: another window may own it.
        assert!(WorkspaceStore::new(root.path())
            .try_acquire_session()
            .unwrap()
            .is_some());
    }

    struct NoStorage;
    impl eframe::Storage for NoStorage {
        fn get_string(&self, _: &str) -> Option<String> {
            None
        }
        fn set_string(&mut self, _: &str, _: String) {}
        fn remove_string(&mut self, _: &str) {}
        fn flush(&mut self) {}
    }

    /// eframe's periodic save (every 30 s) must not wait for the disk.
    #[test]
    fn periodic_app_save_does_not_write_the_workspace_on_the_ui_thread() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("main.py"), "x = 1\n").unwrap();
        let mut settings = Settings::default();
        settings.trust_project(root.path());
        settings.confirm_exit = false;
        let mut app = IdeApp::new(settings, Some(root.path().to_path_buf()));
        app.open_file(&root.path().join("main.py"));
        let (release, seen) = gate(root.path());
        let started = std::time::Instant::now();
        eframe::App::save(&mut app, &mut NoStorage);
        let returned = started.elapsed();
        let writer = seen.recv_timeout(LONG).unwrap();
        assert_ne!(
            writer,
            std::thread::current().id(),
            "the periodic save wrote on the UI thread"
        );
        release.send(true).unwrap();
        // Exit flushes the background commit before the final save.
        release.send(true).unwrap();
        eframe::App::on_exit(&mut app, None);
        let saved = Workspace::try_load(root.path()).unwrap();
        assert_eq!(saved.open_files.len(), 1, "{saved:?}");
        eprintln!("periodic save returned after {returned:?} with the store write held");
    }
}
