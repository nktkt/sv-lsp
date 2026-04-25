//! Probe the CST shape of a representative SystemVerilog snippet.
//!
//! Run with: `cargo run -p sv-syntax --example probe`

use sv_syntax::Parser;

fn main() {
    let src = std::env::args()
        .nth(1)
        .unwrap_or_else(|| {
            r#"
            interface bus_if(input clk);
                logic [7:0] data;
            endinterface

            module real_one; initial $display("module fake"); endmodule
            "#
            .to_string()
        });
    let src = src.as_str();

    let p = Parser::new();
    let tree = p.parse(src, None).expect("parse");
    walk(tree.root_node(), src.as_bytes(), 0);
}

fn walk(node: tree_sitter::Node, src: &[u8], depth: usize) {
    let pad = "  ".repeat(depth);
    let snippet = std::str::from_utf8(&src[node.byte_range()])
        .unwrap_or("")
        .lines()
        .next()
        .unwrap_or("")
        .trim();
    let snippet = if snippet.len() > 60 {
        format!("{}…", &snippet[..60])
    } else {
        snippet.to_string()
    };
    println!("{pad}{} [{}]", node.kind(), snippet);
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, src, depth + 1);
    }
}
