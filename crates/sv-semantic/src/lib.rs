//! Semantic layer.
//!
//! v0.1 carries a stub: the LSP can call into this crate but it returns no
//! diagnostics or type information yet. The shape of the API is the contract
//! we want the slang FFI to satisfy in v0.2+.

use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct CompilationUnit {
    pub files: Vec<PathBuf>,
    pub include_dirs: Vec<PathBuf>,
    pub defines: Vec<(String, Option<String>)>,
}

#[derive(Debug, Clone)]
pub struct SemanticDiagnostic {
    pub file: PathBuf,
    pub start_byte: usize,
    pub end_byte: usize,
    pub severity: Severity,
    pub message: String,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Note,
}

/// Trait the LSP server consumes. The v0.1 implementation is `NullSemantic`.
/// v0.2 plugs in `SlangSemantic` over cxx FFI.
pub trait Semantic: Send + Sync {
    fn elaborate(&self, unit: &CompilationUnit) -> Vec<SemanticDiagnostic>;
}

#[derive(Default)]
pub struct NullSemantic;

impl Semantic for NullSemantic {
    fn elaborate(&self, _unit: &CompilationUnit) -> Vec<SemanticDiagnostic> {
        Vec::new()
    }
}
