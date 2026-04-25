//! Manual incremental cache.
//!
//! v0.1 ships a hand-rolled memoization layer keyed by `(FileId,
//! content_hash)`. v0.2 will replace this with `salsa` once we adopt the new
//! API surface (`#[salsa::tracked]`) — but the public API of this crate
//! intentionally mirrors what the salsa version will look like, so the swap
//! is local.
//!
//! Queries provided:
//!   - `set_source(file, text)` → input
//!   - `symbols(file)` → derived, cached on content hash
//!
//! When the tree-sitter grammar is wired, `parse(file) -> Tree` slots in the
//! middle and `symbols` consumes the tree.

use dashmap::DashMap;
use rustc_hash::FxHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use sv_syntax::{Symbol, collect_symbols};
use sv_vfs::FileId;

#[derive(Default)]
pub struct Index {
    sources: DashMap<FileId, SourceEntry>,
    symbols_cache: DashMap<FileId, CachedSymbols>,
}

struct SourceEntry {
    text: Arc<str>,
    hash: u64,
}

struct CachedSymbols {
    hash: u64,
    symbols: Arc<[Symbol]>,
}

impl Index {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_source(&self, file: FileId, text: impl Into<Arc<str>>) {
        let text: Arc<str> = text.into();
        let hash = hash_text(&text);
        self.sources.insert(file, SourceEntry { text, hash });
    }

    pub fn source(&self, file: FileId) -> Option<Arc<str>> {
        self.sources.get(&file).map(|e| e.text.clone())
    }

    pub fn symbols(&self, file: FileId) -> Arc<[Symbol]> {
        let entry = match self.sources.get(&file) {
            Some(e) => e,
            None => return Arc::from(Vec::<Symbol>::new()),
        };
        let hash = entry.hash;
        let text = entry.text.clone();
        drop(entry);

        if let Some(cached) = self.symbols_cache.get(&file) {
            if cached.hash == hash {
                return cached.symbols.clone();
            }
        }
        let computed: Arc<[Symbol]> = collect_symbols(&text).into();
        self.symbols_cache.insert(
            file,
            CachedSymbols {
                hash,
                symbols: computed.clone(),
            },
        );
        computed
    }
}

fn hash_text(text: &str) -> u64 {
    let mut h = FxHasher::default();
    text.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_until_text_changes() {
        let idx = Index::new();
        let f = FileId(0);
        idx.set_source(f, "module foo; endmodule");
        let s1 = idx.symbols(f);
        assert_eq!(s1.len(), 1);
        assert_eq!(s1[0].name, "foo");
        // Same hash → same Arc reused.
        let s1b = idx.symbols(f);
        assert!(Arc::ptr_eq(&s1, &s1b));

        idx.set_source(f, "module bar; endmodule");
        let s2 = idx.symbols(f);
        assert_eq!(s2[0].name, "bar");
        assert!(!Arc::ptr_eq(&s1, &s2));
    }
}
