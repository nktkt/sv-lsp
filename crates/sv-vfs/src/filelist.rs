//! Minimal subset of the EDA .f filelist format.
//!
//! Supported tokens:
//!   +incdir+<path>[+<path>...]
//!   +define+<name>[=<value>][+...]
//!   -y <path>          library directory
//!   -v <file>          library file
//!   +libext+<ext>[+...]
//!   <path>             plain source file
//!   //, # line comments
//!
//! Anything else is preserved as `Unknown` so callers can warn rather than error.

use camino::Utf8PathBuf;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilelistEntry {
    Source(Utf8PathBuf),
    IncludeDir(Utf8PathBuf),
    Define { name: String, value: Option<String> },
    LibraryDir(Utf8PathBuf),
    LibraryFile(Utf8PathBuf),
    LibExt(String),
    Unknown(String),
}

#[derive(Debug, Default, Clone)]
pub struct Filelist {
    pub entries: Vec<FilelistEntry>,
}

impl Filelist {
    pub fn parse_str(input: &str) -> Self {
        let mut entries = Vec::new();
        let mut tokens = tokenize(input).into_iter().peekable();
        while let Some(tok) = tokens.next() {
            if let Some(stripped) = tok.strip_prefix("+incdir+") {
                for p in stripped.split('+').filter(|s| !s.is_empty()) {
                    entries.push(FilelistEntry::IncludeDir(Utf8PathBuf::from(p)));
                }
            } else if let Some(stripped) = tok.strip_prefix("+define+") {
                for d in stripped.split('+').filter(|s| !s.is_empty()) {
                    let (name, value) = match d.split_once('=') {
                        Some((n, v)) => (n.to_string(), Some(v.to_string())),
                        None => (d.to_string(), None),
                    };
                    entries.push(FilelistEntry::Define { name, value });
                }
            } else if let Some(stripped) = tok.strip_prefix("+libext+") {
                for ext in stripped.split('+').filter(|s| !s.is_empty()) {
                    entries.push(FilelistEntry::LibExt(ext.to_string()));
                }
            } else if tok == "-y" {
                if let Some(p) = tokens.next() {
                    entries.push(FilelistEntry::LibraryDir(Utf8PathBuf::from(p)));
                }
            } else if tok == "-v" {
                if let Some(p) = tokens.next() {
                    entries.push(FilelistEntry::LibraryFile(Utf8PathBuf::from(p)));
                }
            } else if tok.starts_with('-') || tok.starts_with('+') {
                entries.push(FilelistEntry::Unknown(tok));
            } else {
                entries.push(FilelistEntry::Source(Utf8PathBuf::from(tok)));
            }
        }
        Self { entries }
    }

    pub fn parse_path(path: &Path) -> std::io::Result<Self> {
        let text = fs::read_to_string(path)?;
        Ok(Self::parse_str(&text))
    }
}

fn tokenize(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in input.lines() {
        let line = strip_comment(raw_line);
        for tok in line.split_whitespace() {
            out.push(tok.to_string());
        }
    }
    out
}

fn strip_comment(line: &str) -> &str {
    if let Some(idx) = line.find("//") {
        &line[..idx]
    } else if let Some(stripped) = line.strip_prefix('#') {
        // treat full-line # as comment; mid-line # is rare in .f
        let _ = stripped;
        ""
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mixed_filelist() {
        let src = r#"
            // comment
            +incdir+rtl/include+verif/include
            +define+SYNTHESIS+WIDTH=8
            +libext+.sv+.v
            -y lib/
            -v cells/cells.v
            rtl/top.sv
            rtl/sub.sv
        "#;
        let fl = Filelist::parse_str(src);
        assert!(fl.entries.iter().any(
            |e| matches!(e, FilelistEntry::IncludeDir(p) if p.as_str() == "rtl/include")
        ));
        assert!(fl.entries.iter().any(|e| matches!(
            e,
            FilelistEntry::Define { name, value: Some(v) } if name == "WIDTH" && v == "8"
        )));
        assert!(fl.entries.iter().any(
            |e| matches!(e, FilelistEntry::LibExt(ext) if ext == ".sv")
        ));
        assert!(fl.entries.iter().any(
            |e| matches!(e, FilelistEntry::Source(p) if p.as_str() == "rtl/top.sv")
        ));
        assert!(fl.entries.iter().any(
            |e| matches!(e, FilelistEntry::LibraryDir(p) if p.as_str() == "lib/")
        ));
    }
}
