//! Extract `\`include "path"` paths from a SystemVerilog source file.
//!
//! We walk the CST for `include_compiler_directive` nodes rather than doing
//! a regex over the source — that way we automatically skip occurrences
//! inside strings or comments.

use crate::Parser;

pub fn collect_include_paths(text: &str) -> Vec<String> {
    let parser = Parser::new();
    let Some(tree) = parser.parse(text, None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    walk(tree.root_node(), text.as_bytes(), &mut out);
    out
}

fn walk(node: tree_sitter::Node, src: &[u8], out: &mut Vec<String>) {
    if node.kind() == "include_compiler_directive" {
        if let Some(path) = first_quoted_string(node, src) {
            out.push(path);
        }
        // Don't descend further — children are the path itself.
        return;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, src, out);
    }
}

fn first_quoted_string(node: tree_sitter::Node, src: &[u8]) -> Option<String> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "quoted_string" {
            let raw = std::str::from_utf8(&src[child.byte_range()]).ok()?;
            // Strip surrounding double quotes.
            let trimmed = raw.trim_matches('"');
            return Some(trimmed.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_basic_include() {
        let src = r#"`include "defs.svh"
`include "pkg/types.svh"
module foo; endmodule
"#;
        let paths = collect_include_paths(src);
        assert_eq!(paths, vec!["defs.svh".to_string(), "pkg/types.svh".to_string()]);
    }

    #[test]
    fn ignores_includes_in_string_literal() {
        let src = r#"
            module foo;
                initial $display("`include \"fake.svh\"");
            endmodule
        "#;
        let paths = collect_include_paths(src);
        assert!(paths.is_empty(), "got: {paths:?}");
    }
}
