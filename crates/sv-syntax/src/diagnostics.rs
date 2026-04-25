//! Syntax-level diagnostics derived from the tree-sitter CST.
//!
//! tree-sitter marks unparseable regions with `ERROR` nodes and missing
//! mandatory tokens with `MISSING` nodes (`is_missing()`). We surface both
//! as LSP-level diagnostics. This is intentionally conservative: false
//! positives confuse users more than missing errors do, so when the parser
//! recovers we trust it.

use crate::Parser;

#[derive(Debug, Clone)]
pub struct SyntaxDiagnostic {
    pub start_byte: usize,
    pub end_byte: usize,
    pub message: String,
}

pub fn collect_syntax_diagnostics(text: &str) -> Vec<SyntaxDiagnostic> {
    let parser = Parser::new();
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk(tree.root_node(), &mut out);
    out
}

fn walk(node: tree_sitter::Node, out: &mut Vec<SyntaxDiagnostic>) {
    if node.is_missing() {
        out.push(SyntaxDiagnostic {
            start_byte: node.start_byte(),
            end_byte: node.end_byte().max(node.start_byte() + 1),
            message: format!("missing `{}`", node.kind()),
        });
        return;
    }
    if node.is_error() {
        // Avoid drowning the user in nested ERRORs — only report the outermost.
        out.push(SyntaxDiagnostic {
            start_byte: node.start_byte(),
            end_byte: node.end_byte(),
            message: "syntax error".to_string(),
        });
        return;
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        walk(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_unterminated_module() {
        let src = "module foo;"; // no `endmodule`
        let diags = collect_syntax_diagnostics(src);
        assert!(!diags.is_empty(), "expected syntax diagnostics");
    }

    #[test]
    fn clean_module_has_no_diagnostics() {
        let src = "module foo;\nendmodule\n";
        let diags = collect_syntax_diagnostics(src);
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
    }
}
