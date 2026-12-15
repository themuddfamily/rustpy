//! An immutable view of one version of a document's text, shared by every
//! consumer of that version.
use std::cell::Cell;
use std::sync::{Arc, OnceLock};

use ropey::Rope;
use rustpy_core::TextSize;

/// The text of one document version. Cloning is cheap (a reference count),
/// taking one from a [`crate::Document`] is cheap (the rope shares its
/// nodes), and the contiguous text is built at most once per version, on the
/// first [`TextSnapshot::text`] call: on the thread of whichever consumer
/// needs it first (a background job, so the UI thread does not copy the
/// document), then shared by all the others.
#[derive(Clone)]
pub struct TextSnapshot(Arc<Inner>);

struct Inner {
    version: u64,
    rope: Rope,
    text: OnceLock<Arc<str>>,
}

impl std::fmt::Debug for TextSnapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextSnapshot")
            .field("version", &self.0.version)
            .field("len", &self.0.rope.len_bytes())
            .field("materialized", &self.is_materialized())
            .finish()
    }
}

impl TextSnapshot {
    pub(crate) fn new(version: u64, rope: Rope) -> Self {
        Self(Arc::new(Inner {
            version,
            rope,
            text: OnceLock::new(),
        }))
    }

    /// The document version this is the text of.
    pub fn version(&self) -> u64 {
        self.0.version
    }

    pub fn len(&self) -> TextSize {
        TextSize::new(self.0.rope.len_bytes() as u32)
    }

    pub fn is_empty(&self) -> bool {
        self.0.rope.len_bytes() == 0
    }

    /// The text as a rope (no copy).
    pub fn rope(&self) -> &Rope {
        &self.0.rope
    }

    /// The whole text, built on the first call for this version.
    pub fn text(&self) -> &str {
        self.shared_text_ref()
    }

    /// [`Self::text`] as a shared allocation, for consumers that keep it.
    pub fn shared_text(&self) -> Arc<str> {
        Arc::clone(self.shared_text_ref())
    }

    fn shared_text_ref(&self) -> &Arc<str> {
        self.0.text.get_or_init(|| {
            note_whole_text_copy();
            let mut text = String::with_capacity(self.0.rope.len_bytes());
            for chunk in self.0.rope.chunks() {
                text.push_str(chunk);
            }
            Arc::from(text)
        })
    }

    /// Whether the contiguous text has been built yet.
    pub fn is_materialized(&self) -> bool {
        self.0.text.get().is_some()
    }

    /// Both are the same snapshot (of the same version of one document).
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.0, &b.0)
    }
}

/// A snapshot of `text` alone (version 0), for callers that hold text but no
/// document (tests, one-off pushes).
impl From<&str> for TextSnapshot {
    fn from(text: &str) -> Self {
        let snapshot = Self::new(0, Rope::from_str(text));
        let _ = snapshot.0.text.set(Arc::from(text));
        snapshot
    }
}

impl From<String> for TextSnapshot {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

thread_local! {
    static WHOLE_TEXT_COPIES: Cell<u64> = const { Cell::new(0) };
}

/// Counts a copy of a whole document's text made on this thread.
pub(crate) fn note_whole_text_copy() {
    let _ = WHOLE_TEXT_COPIES.try_with(|n| n.set(n.get() + 1));
}

/// How many copies of a whole document's text ([`crate::Document::text`],
/// a snapshot's text built) this thread has made: lets tests check that a
/// path (a frame of the UI thread) copies no document.
#[doc(hidden)]
pub fn whole_text_copies_on_this_thread() -> u64 {
    WHOLE_TEXT_COPIES.try_with(Cell::get).unwrap_or(0)
}
