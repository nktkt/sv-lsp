//! Thin wrapper around tree-sitter-systemverilog.

mod diagnostics;
mod includes;
mod symbols;

use std::sync::Mutex;
use tree_sitter::{InputEdit, Tree};

pub use diagnostics::{SyntaxDiagnostic, collect_syntax_diagnostics};
pub use includes::collect_include_paths;
pub use symbols::{Symbol, SymbolKind, collect_symbols};

pub struct Parser {
    inner: Mutex<tree_sitter::Parser>,
}

impl Parser {
    pub fn new() -> Self {
        let mut parser = tree_sitter::Parser::new();
        let language = tree_sitter_systemverilog::LANGUAGE.into();
        parser
            .set_language(&language)
            .expect("tree-sitter-systemverilog grammar must load");
        Self {
            inner: Mutex::new(parser),
        }
    }

    pub fn parse(&self, text: &str, old: Option<&Tree>) -> Option<Tree> {
        let mut p = self.inner.lock().ok()?;
        p.parse(text, old)
    }
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

pub fn make_input_edit(
    start_byte: usize,
    old_end_byte: usize,
    new_end_byte: usize,
    start_position: tree_sitter::Point,
    old_end_position: tree_sitter::Point,
    new_end_position: tree_sitter::Point,
) -> InputEdit {
    InputEdit {
        start_byte,
        old_end_byte,
        new_end_byte,
        start_position,
        old_end_position,
        new_end_position,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_module() {
        let p = Parser::new();
        let src = "module foo;\nendmodule\n";
        let tree = p.parse(src, None).expect("parse");
        let root = tree.root_node();
        assert!(!root.has_error(), "tree had errors:\n{}", root.to_sexp());
        assert_eq!(root.kind(), "source_file");
    }
}
