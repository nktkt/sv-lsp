//! Symbol extraction.
//!
//! Two implementations are exposed:
//!   * `collect_symbols` — uses the tree-sitter CST.
//!   * `collect_symbols_lexical` — fallback that recognises only top-level
//!     keywords. Useful when the grammar fails to load (it shouldn't) and as
//!     a sanity check in tests.
//!
//! From v0.3 we also collect "minor" symbols — ports, parameters, variables,
//! nets — but only at module/interface/package/class scope. Locals inside
//! function bodies or `always`/`initial` blocks are intentionally skipped:
//! they are noise in workspace-wide symbol search, and goto-definition for
//! those is better solved by full elaboration in v0.4 anyway.

use crate::Parser;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SymbolKind {
    Module,
    Interface,
    Package,
    Class,
    Function,
    Task,
    Typedef,
    Port,
    Parameter,
    Variable,
    Net,
}

#[derive(Debug, Clone)]
pub struct Symbol {
    pub kind: SymbolKind,
    pub name: String,
    /// Byte offset of the identifier itself.
    pub name_offset: usize,
    pub name_len: usize,
    /// Enclosing scope path joined with `::`, e.g. `"pkg_a::C"`. `None` when
    /// the symbol is at compilation-unit scope.
    pub container: Option<String>,
}

pub fn collect_symbols(text: &str) -> Vec<Symbol> {
    let parser = Parser::new();
    match parser.parse(text, None) {
        Some(tree) => collect_from_tree(&tree, text.as_bytes()),
        None => collect_symbols_lexical(text),
    }
}

fn collect_from_tree(tree: &tree_sitter::Tree, src: &[u8]) -> Vec<Symbol> {
    let mut out = Vec::new();
    let mut scope: Vec<String> = Vec::new();
    walk(tree.root_node(), src, &mut out, &mut scope, false);
    out
}

/// Walk the CST. `in_statement` is true when we're inside something whose
/// children should be treated as locals. `scope` is the current container
/// path (e.g. `["pkg_a", "C"]` while walking inside `pkg_a::C`).
fn walk(
    node: tree_sitter::Node,
    src: &[u8],
    out: &mut Vec<Symbol>,
    scope: &mut Vec<String>,
    in_statement: bool,
) {
    let mut next_in_statement = in_statement;
    let mut pushed_scope = false;

    let major_kind: Option<SymbolKind> = match node.kind() {
        "module_declaration" => Some(SymbolKind::Module),
        "interface_declaration" => Some(SymbolKind::Interface),
        "package_declaration" => Some(SymbolKind::Package),
        "class_declaration" => Some(SymbolKind::Class),
        "function_declaration" => Some(SymbolKind::Function),
        "task_declaration" => Some(SymbolKind::Task),
        "type_declaration" => Some(SymbolKind::Typedef),
        _ => None,
    };

    if let Some(k) = major_kind {
        if let Some(name_node) = find_name(node, k) {
            push_symbol(out, src, k, name_node, scope);
            // Containers contribute to nested scope; typedef does not.
            if matches!(
                k,
                SymbolKind::Module
                    | SymbolKind::Interface
                    | SymbolKind::Package
                    | SymbolKind::Class
                    | SymbolKind::Function
                    | SymbolKind::Task
            ) {
                if let Ok(name) = std::str::from_utf8(&src[name_node.byte_range()]) {
                    scope.push(name.to_string());
                    pushed_scope = true;
                }
            }
        }
        if matches!(k, SymbolKind::Function | SymbolKind::Task) {
            next_in_statement = true;
        }
    } else if !in_statement {
        if let Some((kind, id)) = minor_symbol(node) {
            push_symbol(out, src, kind, id, scope);
        }
    }

    if matches!(
        node.kind(),
        "initial_construct"
            | "always_construct"
            | "final_construct"
            | "always_keyword"
            | "function_statement_or_null"
            | "task_statement_or_null"
    ) {
        next_in_statement = true;
    }

    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        walk(child, src, out, scope, next_in_statement);
    }

    if pushed_scope {
        scope.pop();
    }
}

fn push_symbol(
    out: &mut Vec<Symbol>,
    src: &[u8],
    kind: SymbolKind,
    id: tree_sitter::Node,
    scope: &[String],
) {
    if let Ok(name) = std::str::from_utf8(&src[id.byte_range()]) {
        let container = if scope.is_empty() {
            None
        } else {
            Some(scope.join("::"))
        };
        out.push(Symbol {
            kind,
            name: name.to_string(),
            name_offset: id.start_byte(),
            name_len: id.end_byte() - id.start_byte(),
            container,
        });
    }
}

/// Try to extract a (kind, name-node) pair for "minor" declaration nodes.
fn minor_symbol(node: tree_sitter::Node) -> Option<(SymbolKind, tree_sitter::Node)> {
    match node.kind() {
        "ansi_port_declaration" => {
            // The port name is the last simple_identifier under the node —
            // earlier identifiers can appear inside the type expression (e.g.
            // `input my_pkg::T x` — `my_pkg` and `T` come first).
            last_simple_identifier_direct(node).map(|id| (SymbolKind::Port, id))
        }
        "param_assignment" | "type_assignment" => {
            first_simple_identifier_direct(node).map(|id| (SymbolKind::Parameter, id))
        }
        "variable_decl_assignment" => {
            first_simple_identifier_direct(node).map(|id| (SymbolKind::Variable, id))
        }
        "net_decl_assignment" => {
            first_simple_identifier_direct(node).map(|id| (SymbolKind::Net, id))
        }
        _ => None,
    }
}

fn find_name<'tree>(
    node: tree_sitter::Node<'tree>,
    kind: SymbolKind,
) -> Option<tree_sitter::Node<'tree>> {
    match kind {
        SymbolKind::Module => descend_then_first_id(
            node,
            &["module_ansi_header", "module_nonansi_header"],
        ),
        SymbolKind::Interface => descend_then_first_id(
            node,
            &["interface_ansi_header", "interface_nonansi_header"],
        ),
        SymbolKind::Package | SymbolKind::Class => first_simple_identifier_direct(node),
        SymbolKind::Function | SymbolKind::Task => descend_then_first_id(
            node,
            &["function_body_declaration", "task_body_declaration"],
        ),
        SymbolKind::Typedef => {
            // For `typedef <type> <name>;` the name is the last
            // `simple_identifier` direct child.
            last_simple_identifier_direct(node)
        }
        // Minor kinds are handled in `minor_symbol`, not here.
        _ => None,
    }
}

fn descend_then_first_id<'tree>(
    node: tree_sitter::Node<'tree>,
    wrapper_kinds: &[&str],
) -> Option<tree_sitter::Node<'tree>> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if wrapper_kinds.contains(&child.kind()) {
            if let Some(id) = first_simple_identifier_direct(child) {
                return Some(id);
            }
        }
    }
    first_simple_identifier_direct(node)
}

fn first_simple_identifier_direct(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if child.kind() == "simple_identifier" {
            return Some(child);
        }
    }
    None
}

fn last_simple_identifier_direct(node: tree_sitter::Node) -> Option<tree_sitter::Node> {
    let mut cursor = node.walk();
    let mut last = None;
    for child in node.named_children(&mut cursor) {
        if child.kind() == "simple_identifier" {
            last = Some(child);
        }
    }
    last
}

/// Lexical fallback. Same algorithm as v0.1.
pub fn collect_symbols_lexical(text: &str) -> Vec<Symbol> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'/' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                i = (i + 1).min(bytes.len());
            }
            c if is_ident_start(c) => {
                let start = i;
                while i < bytes.len() && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                let word = &text[start..i];
                if let Some(kind) = keyword_kind(word) {
                    if let Some((name, name_off, name_len)) = next_identifier(text, i) {
                        out.push(Symbol {
                            kind,
                            name,
                            name_offset: name_off,
                            name_len,
                            container: None,
                        });
                    }
                }
            }
            _ => i += 1,
        }
    }
    out
}

fn keyword_kind(w: &str) -> Option<SymbolKind> {
    Some(match w {
        "module" | "macromodule" => SymbolKind::Module,
        "interface" => SymbolKind::Interface,
        "package" => SymbolKind::Package,
        "class" => SymbolKind::Class,
        "function" => SymbolKind::Function,
        "task" => SymbolKind::Task,
        "typedef" => SymbolKind::Typedef,
        _ => return None,
    })
}

fn next_identifier(text: &str, mut i: usize) -> Option<(String, usize, usize)> {
    let bytes = text.as_bytes();
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            return None;
        }
        let start = i;
        if !is_ident_start(bytes[i]) {
            return None;
        }
        while i < bytes.len() && is_ident_cont(bytes[i]) {
            i += 1;
        }
        let word_end = i;
        let mut j = i;
        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
            j += 1;
        }
        let next = bytes.get(j).copied();
        let is_terminator = matches!(next, Some(b'(') | Some(b';') | Some(b'#') | Some(b','))
            || matches!(next, Some(b':' | b'<' | b'='))
            || j >= bytes.len();
        if is_terminator {
            let name = text[start..word_end].to_string();
            return Some((name, start, word_end - start));
        }
    }
}

fn is_ident_start(c: u8) -> bool {
    c.is_ascii_alphabetic() || c == b'_'
}

fn is_ident_cont(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'$'
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cst_finds_module_function_class() {
        let src = r#"
            package p;
                class C;
                    function int f(int x);
                        return x;
                    endfunction
                    task t();
                    endtask
                    typedef logic [7:0] byte_t;
                endclass
            endpackage

            interface bus_if(input clk);
            endinterface

            module top;
            endmodule
        "#;
        let syms = collect_symbols(src);
        let names: Vec<_> = syms.iter().map(|s| (s.kind, s.name.as_str())).collect();
        assert!(names.contains(&(SymbolKind::Package, "p")));
        assert!(names.contains(&(SymbolKind::Class, "C")));
        assert!(names.contains(&(SymbolKind::Function, "f")));
        assert!(names.contains(&(SymbolKind::Task, "t")));
        assert!(names.contains(&(SymbolKind::Typedef, "byte_t")));
        assert!(names.contains(&(SymbolKind::Interface, "bus_if")));
        assert!(names.contains(&(SymbolKind::Module, "top")));
    }

    #[test]
    fn cst_skips_keywords_in_strings() {
        let src = r#"module real_one; initial $display("module fake"); endmodule"#;
        let mods = collect_symbols(src)
            .into_iter()
            .filter(|s| s.kind == SymbolKind::Module)
            .count();
        assert_eq!(mods, 1);
    }

    #[test]
    fn cst_collects_ports_parameters_and_signals() {
        let src = r#"
            module top #(
                parameter int WIDTH = 8
            ) (
                input  logic clk,
                input  logic rst_n,
                output logic [WIDTH-1:0] data
            );
                logic [WIDTH-1:0] internal;
                wire enable;
                localparam DEPTH = 16;
            endmodule
        "#;
        let syms = collect_symbols(src);
        let by_kind = |k: SymbolKind| -> Vec<&str> {
            syms.iter().filter(|s| s.kind == k).map(|s| s.name.as_str()).collect()
        };
        assert!(by_kind(SymbolKind::Module).contains(&"top"));
        let ports = by_kind(SymbolKind::Port);
        assert!(ports.contains(&"clk"), "ports = {:?}", ports);
        assert!(ports.contains(&"rst_n"), "ports = {:?}", ports);
        assert!(ports.contains(&"data"), "ports = {:?}", ports);
        let params = by_kind(SymbolKind::Parameter);
        assert!(params.contains(&"WIDTH"), "params = {:?}", params);
        assert!(params.contains(&"DEPTH"), "params = {:?}", params);
        let vars = by_kind(SymbolKind::Variable);
        assert!(vars.contains(&"internal"), "vars = {:?}", vars);
        let nets = by_kind(SymbolKind::Net);
        assert!(nets.contains(&"enable"), "nets = {:?}", nets);
    }

    #[test]
    fn cst_skips_locals_inside_initial_block() {
        // Variables declared inside an `initial` block should NOT show up
        // in our symbol list.
        let src = r#"
            module top;
                initial begin
                    int local_var = 0;
                    automatic logic [7:0] tmp;
                end
            endmodule
        "#;
        let syms = collect_symbols(src);
        let names: Vec<_> = syms.iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"top"));
        assert!(!names.contains(&"local_var"), "leaked local: {names:?}");
        assert!(!names.contains(&"tmp"), "leaked local: {names:?}");
    }

    #[test]
    fn container_path_tracks_nesting() {
        let src = r#"
            package my_pkg;
                typedef logic [7:0] T;
                class C;
                    function void m();
                    endfunction
                endclass
            endpackage
        "#;
        let syms = collect_symbols(src);
        let by_name = |n: &str| -> Option<Symbol> {
            syms.iter().find(|s| s.name == n).cloned()
        };
        assert_eq!(by_name("my_pkg").and_then(|s| s.container), None);
        assert_eq!(
            by_name("T").and_then(|s| s.container).as_deref(),
            Some("my_pkg")
        );
        assert_eq!(
            by_name("C").and_then(|s| s.container).as_deref(),
            Some("my_pkg")
        );
        assert_eq!(
            by_name("m").and_then(|s| s.container).as_deref(),
            Some("my_pkg::C")
        );
    }

    #[test]
    fn lexical_still_works_as_fallback() {
        let src = "module foo; endmodule";
        let syms = collect_symbols_lexical(src);
        assert_eq!(syms.len(), 1);
        assert_eq!(syms[0].name, "foo");
    }
}
