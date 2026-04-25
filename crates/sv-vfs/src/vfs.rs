use camino::Utf8PathBuf;
use dashmap::DashMap;
use ropey::Rope;
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU32, Ordering};

#[derive(Copy, Clone, Eq, PartialEq, Ord, PartialOrd, Hash, Debug)]
pub struct FileId(pub u32);

#[derive(Default)]
pub struct Vfs {
    next_id: AtomicU32,
    by_path: DashMap<Utf8PathBuf, FileId>,
    by_id: DashMap<FileId, FileEntry>,
}

#[derive(Clone)]
struct FileEntry {
    path: Utf8PathBuf,
    text: Rope,
    version: i32,
    content_hash: u64,
}

impl Vfs {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn intern(&self, path: Utf8PathBuf) -> FileId {
        if let Some(existing) = self.by_path.get(&path) {
            return *existing;
        }
        let id = FileId(self.next_id.fetch_add(1, Ordering::Relaxed));
        self.by_path.insert(path.clone(), id);
        self.by_id.insert(
            id,
            FileEntry {
                path,
                text: Rope::new(),
                version: 0,
                content_hash: 0,
            },
        );
        id
    }

    pub fn set_text(&self, id: FileId, text: String, version: i32) {
        let mut hasher = FxHasher::default();
        text.hash(&mut hasher);
        let content_hash = hasher.finish();
        if let Some(mut entry) = self.by_id.get_mut(&id) {
            entry.text = Rope::from_str(&text);
            entry.version = version;
            entry.content_hash = content_hash;
        }
    }

    pub fn text(&self, id: FileId) -> Option<String> {
        self.by_id.get(&id).map(|e| e.text.to_string())
    }

    pub fn path(&self, id: FileId) -> Option<Utf8PathBuf> {
        self.by_id.get(&id).map(|e| e.path.clone())
    }

    pub fn lookup(&self, path: &Utf8PathBuf) -> Option<FileId> {
        self.by_path.get(path).map(|v| *v)
    }
}
