//! Option search for the Settings dialog.
//!
//! A query matches a page when the page shows a serialized option whose name
//! (`editor tab size`) contains every word of the query. Finding which pages
//! show an option means changing it and deserializing all settings again, so
//! the option-to-page index is built once, on a background task when the
//! dialog opens; each keystroke then only compares strings.

use super::{page_modified, SettingsPage, TREE};
use rustpy_core::{TaskHandle, TaskManager};
use rustpy_settings::{dialogs, Settings};
use serde_json::Value;
use std::sync::Arc;

/// A set of Settings pages.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct PageSet(u128);

impl PageSet {
    fn insert(&mut self, page: SettingsPage) {
        self.0 |= 1 << page as u32;
    }

    pub(super) fn contains(self, page: SettingsPage) -> bool {
        self.0 & (1 << page as u32) != 0
    }

    fn union(self, other: PageSet) -> PageSet {
        PageSet(self.0 | other.0)
    }
}

const _: () = assert!((SettingsPage::PathVariables as u32) < 128);

/// Every option leaf with the pages that show it.
pub(super) struct SearchIndex {
    /// `(lowercase option name, pages that show it)`.
    options: Vec<(String, PageSet)>,
    /// The thread that built the index (tests check it was not the UI thread).
    #[cfg(test)]
    pub built_on: std::thread::ThreadId,
}

impl SearchIndex {
    /// Probes every serialized option of `settings` against every page.
    /// Slow (one full deserialization per option): run it off the UI thread.
    pub(super) fn build(settings: &Settings, cancelled: &dyn Fn() -> bool) -> Option<Self> {
        let current = serde_json::to_value(settings).unwrap_or_default();
        let defaults = serde_json::to_value(Settings::default()).unwrap_or_default();
        let pages = all_pages();
        let mut options = Vec::new();
        for path in dialogs::leaves(&current) {
            if cancelled() {
                return None;
            }
            let existing = dialogs::at(&current, &path).cloned().unwrap_or_default();
            let replacement = match existing {
                Value::Bool(value) => Value::Bool(!value),
                Value::String(value) => Value::String(format!("{value}_probe")),
                Value::Number(_) => Value::from(12345),
                _ => dialogs::at(&defaults, &path)
                    .cloned()
                    .unwrap_or(Value::Null),
            };
            let mut probe = current.clone();
            if !dialogs::replace(&mut probe, &path, replacement) {
                continue;
            }
            let Ok(candidate) = serde_json::from_value::<Settings>(probe) else {
                continue;
            };
            let mut shown = PageSet::default();
            for page in &pages {
                if page_modified(*page, settings, &candidate) {
                    shown.insert(*page);
                }
            }
            if shown != PageSet::default() {
                options.push((path.join(" ").replace('_', " ").to_lowercase(), shown));
            }
        }
        Some(Self {
            options,
            #[cfg(test)]
            built_on: std::thread::current().id(),
        })
    }

    /// Pages showing an option whose name contains every word of `filter`
    /// (already lowercase).
    pub(super) fn pages_matching(&self, filter: &str) -> PageSet {
        let words: Vec<&str> = filter.split_whitespace().collect();
        if words.is_empty() {
            return PageSet(u128::MAX);
        }
        self.options
            .iter()
            .filter(|(name, _)| words.iter().all(|word| name.contains(word)))
            .fold(PageSet::default(), |set, (_, pages)| set.union(*pages))
    }
}

fn all_pages() -> Vec<SettingsPage> {
    TREE.iter()
        .flat_map(|(_, pages)| pages.iter().map(|(_, page)| *page))
        .collect()
}

/// The dialog's index: built in the background, then answered per query.
#[derive(Default)]
pub(in crate::app) struct SettingsSearch {
    building: Option<TaskHandle<Option<SearchIndex>>>,
    index: Option<Arc<SearchIndex>>,
    /// The last query and its answer: a frame without typing reuses it.
    last: Option<(String, PageSet)>,
    /// How many builds were started (tests check one per opening).
    pub builds: usize,
}

impl SettingsSearch {
    /// Starts building the index for `settings` (the dialog opened or was applied).
    pub(super) fn start(&mut self, settings: &Settings) {
        if let Some(task) = self.building.take() {
            task.cancel();
        }
        self.last = None;
        self.builds += 1;
        let settings = settings.clone();
        self.building = Some(
            TaskManager::global()
                .task("Index settings for search")
                .hidden()
                .spawn(move |progress| {
                    Ok(SearchIndex::build(&settings, &|| progress.is_cancelled()))
                }),
        );
    }

    /// Takes a finished build; true while it still runs.
    pub(super) fn poll(&mut self) -> bool {
        if let Some(task) = &mut self.building {
            match task.try_result() {
                None => return true,
                Some(result) => {
                    self.building = None;
                    self.last = None;
                    if let Ok(Some(index)) = result {
                        self.index = Some(Arc::new(index));
                    }
                }
            }
        }
        false
    }

    /// Whether the index is still being built.
    #[cfg(test)]
    pub(super) fn is_building(&self) -> bool {
        self.building.is_some()
    }

    /// Pages showing an option that matches `filter` (lowercase, trimmed);
    /// none until the index is ready.
    pub(super) fn pages_matching(&mut self, filter: &str) -> PageSet {
        if let Some((query, pages)) = &self.last {
            if query == filter {
                return *pages;
            }
        }
        let Some(index) = &self.index else {
            return PageSet::default();
        };
        let pages = index.pages_matching(filter);
        self.last = Some((filter.to_owned(), pages));
        pages
    }

    #[cfg(test)]
    pub(super) fn index(&self) -> Option<&SearchIndex> {
        self.index.as_deref()
    }

    /// Blocks until the build ends (tests).
    #[cfg(test)]
    pub(super) fn wait(&mut self) {
        if let Some(task) = self.building.take() {
            if let Ok(Some(index)) = task.wait() {
                self.index = Some(Arc::new(index));
            }
            self.last = None;
        }
    }
}
