//! Workspace-wide source discovery.
//!
//! Given a root path, walk it (skipping common heavy directories) and
//! collect every `.sv` / `.svh` / `.v` / `.vh` file. We keep this simple:
//! no .gitignore parsing yet — instead a hard-coded skip list. That covers
//! the 95% case (target, build, .git, node_modules, etc.).

use std::path::{Path, PathBuf};
use walkdir::{DirEntry, WalkDir};

const SKIP_DIRS: &[&str] = &[
    ".git",
    "target",
    "build",
    "node_modules",
    ".bender",
    ".fusesoc",
    "obj_dir",      // verilator
    "synth-out",    // OpenTitan-ish
];

const SOURCE_EXTS: &[&str] = &["sv", "svh", "v", "vh"];

pub fn discover_sources(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let walker = WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_skipped(e));
    for entry in walker.flatten() {
        if entry.file_type().is_file() && has_source_ext(entry.path()) {
            out.push(entry.into_path());
        }
    }
    out
}

fn is_skipped(entry: &DirEntry) -> bool {
    if !entry.file_type().is_dir() {
        return false;
    }
    let name = entry.file_name().to_string_lossy();
    SKIP_DIRS.iter().any(|s| *s == name)
}

fn has_source_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| SOURCE_EXTS.iter().any(|s| s.eq_ignore_ascii_case(e)))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::Write;

    #[test]
    fn finds_sv_files_and_skips_target() {
        let dir = tempdir();
        fs::create_dir_all(dir.path().join("rtl")).unwrap();
        fs::create_dir_all(dir.path().join("target")).unwrap();
        write_file(&dir.path().join("rtl/a.sv"), "module a; endmodule");
        write_file(&dir.path().join("rtl/b.svh"), "");
        write_file(&dir.path().join("rtl/notes.md"), "");
        write_file(&dir.path().join("target/c.sv"), "");

        let mut found = discover_sources(dir.path());
        found.sort();
        let names: Vec<_> = found
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&"a.sv".to_string()));
        assert!(names.contains(&"b.svh".to_string()));
        assert!(!names.contains(&"c.sv".to_string()));
        assert!(!names.contains(&"notes.md".to_string()));
    }

    fn tempdir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn write_file(path: &std::path::Path, content: &str) {
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
    }
}
