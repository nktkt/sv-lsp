//! End-to-end LSP integration test.
//!
//! Spawns the compiled `sv-lsp` binary, drives it over stdio with the
//! standard LSP framing, and verifies that goto-definition / hover return
//! the expected payloads. Reads responses synchronously between requests
//! so we don't rely on shell-script sleep timing.

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use tempfile::TempDir;
use url::Url;

struct LspProc {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    next_id: i64,
}

impl LspProc {
    fn spawn() -> Self {
        let exe = bin_path();
        let mut child = Command::new(&exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("failed to spawn {}: {e}", exe.display()));
        let stdin = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        Self {
            child,
            stdin,
            reader: BufReader::new(stdout),
            next_id: 0,
        }
    }

    fn send_raw(&mut self, body: &str) {
        write!(self.stdin, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        self.stdin.write_all(body.as_bytes()).unwrap();
        self.stdin.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: serde_json::Value) -> serde_json::Value {
        self.next_id += 1;
        let id = self.next_id;
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        self.send_raw(&body.to_string());
        self.read_until_id(id)
    }

    fn notify(&mut self, method: &str, params: serde_json::Value) {
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "method": method,
            "params": params,
        });
        self.send_raw(&body.to_string());
    }

    fn read_message(&mut self) -> serde_json::Value {
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut content_length: Option<usize> = None;
        loop {
            if Instant::now() > deadline {
                panic!("timed out reading LSP header");
            }
            let mut line = String::new();
            let n = self.reader.read_line(&mut line).expect("read header");
            if n == 0 {
                panic!("server closed stdout while reading header");
            }
            let trimmed = line.trim_end_matches(['\r', '\n']);
            if trimmed.is_empty() {
                break;
            }
            if let Some(rest) = trimmed.strip_prefix("Content-Length:") {
                content_length = Some(rest.trim().parse().expect("parse content-length"));
            }
        }
        let len = content_length.expect("missing Content-Length");
        let mut buf = vec![0u8; len];
        self.reader.read_exact(&mut buf).expect("read body");
        serde_json::from_slice(&buf).expect("parse JSON-RPC body")
    }

    fn read_until_id(&mut self, id: i64) -> serde_json::Value {
        loop {
            let msg = self.read_message();
            if msg.get("id") == Some(&serde_json::json!(id)) {
                return msg;
            }
            // Otherwise it's a notification (e.g. publishDiagnostics) or a
            // log message. Drop and keep reading.
        }
    }

    fn shutdown(&mut self) {
        // tower-lsp's exit notification doesn't always tear the stdio loop
        // down promptly when the parent already has the streams open, so we
        // skip the polite handshake and just SIGKILL. The Drop impl handles
        // cases where the test panics before we get here.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for LspProc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn bin_path() -> PathBuf {
    // Cargo sets CARGO_BIN_EXE_<name> for binary targets in the same crate
    // that the integration test belongs to.
    let p = env!("CARGO_BIN_EXE_sv-lsp");
    PathBuf::from(p)
}

#[test]
fn initialize_didopen_definition_hover() {
    let mut p = LspProc::spawn();

    let init = p.request(
        "initialize",
        serde_json::json!({
            "capabilities": {},
            "processId": null,
            "rootUri": null,
        }),
    );
    let server_info = init["result"]["serverInfo"].clone();
    assert_eq!(server_info["name"], "sv-lsp");

    p.notify("initialized", serde_json::json!({}));

    p.notify(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": "file:///tmp/x.sv",
                "languageId": "systemverilog",
                "version": 1,
                // module foo;
                //   wire bar;
                // endmodule
                // wire baz = bar + 1;
                "text": "module foo;\n  wire bar;\nendmodule\n// wire baz = bar + 1;\n",
            }
        }),
    );

    // Definition for `foo` (line 0, char 8 lands inside the identifier).
    let def = p.request(
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": "file:///tmp/x.sv" },
            "position": { "line": 0, "character": 8 },
        }),
    );
    let result = &def["result"];
    // Single-file hit returns Scalar variant — a Location object.
    assert!(
        result.get("uri").is_some() || result.is_array(),
        "definition response missing location: {result}"
    );
    if let Some(uri) = result.get("uri") {
        assert_eq!(uri, "file:///tmp/x.sv");
    }

    // Hover at the same position — should produce a markdown block.
    let hover = p.request(
        "textDocument/hover",
        serde_json::json!({
            "textDocument": { "uri": "file:///tmp/x.sv" },
            "position": { "line": 0, "character": 8 },
        }),
    );
    let hover_value = hover["result"]["contents"]["value"].as_str().unwrap();
    assert!(hover_value.contains("module foo;"), "hover body: {hover_value}");
    assert!(hover_value.contains("module"), "hover body: {hover_value}");

    p.shutdown();
}

#[test]
fn pkg_qualified_definition_picks_correct_package() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("pkg_a.sv"),
        "package pkg_a;\n  typedef logic [7:0] T;\nendpackage\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("pkg_b.sv"),
        "package pkg_b;\n  typedef logic [15:0] T;\nendpackage\n",
    )
    .unwrap();
    let main_path = dir.path().join("main.sv");
    fs::write(
        &main_path,
        "module top;\n  pkg_a::T a;\n  pkg_b::T b;\nendmodule\n",
    )
    .unwrap();

    let mut p = LspProc::spawn();
    p.request(
        "initialize",
        serde_json::json!({
            "capabilities": {},
            "processId": null,
            "rootUri": null,
        }),
    );
    p.notify("initialized", serde_json::json!({}));

    // Open both packages explicitly so we don't depend on the async workspace
    // scan landing in time.
    for name in ["pkg_a.sv", "pkg_b.sv"] {
        let path = dir.path().join(name);
        let uri = Url::from_file_path(&path).unwrap().to_string();
        p.notify(
            "textDocument/didOpen",
            serde_json::json!({
                "textDocument": {
                    "uri": uri,
                    "languageId": "systemverilog",
                    "version": 1,
                    "text": fs::read_to_string(&path).unwrap(),
                }
            }),
        );
    }

    let main_uri = Url::from_file_path(&main_path).unwrap().to_string();
    p.notify(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "systemverilog",
                "version": 1,
                "text": fs::read_to_string(&main_path).unwrap(),
            }
        }),
    );

    // Cursor on `T` in `pkg_a::T` (line 1, char 9).
    let def_a = p.request(
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 1, "character": 9 },
        }),
    );
    let result_a = &def_a["result"];
    let location_a = if result_a.is_array() {
        result_a.as_array().unwrap()[0].clone()
    } else {
        result_a.clone()
    };
    assert!(
        location_a["uri"].as_str().unwrap().contains("pkg_a.sv"),
        "expected pkg_a.sv, got {location_a}"
    );

    // Cursor on `T` in `pkg_b::T` (line 2, char 9).
    let def_b = p.request(
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 2, "character": 9 },
        }),
    );
    let result_b = &def_b["result"];
    let location_b = if result_b.is_array() {
        result_b.as_array().unwrap()[0].clone()
    } else {
        result_b.clone()
    };
    assert!(
        location_b["uri"].as_str().unwrap().contains("pkg_b.sv"),
        "expected pkg_b.sv, got {location_b}"
    );

    p.shutdown();
}

#[test]
fn include_resolution_pulls_in_referenced_file() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("defs.svh"),
        "typedef logic [3:0] nibble_t;\n",
    )
    .unwrap();
    let main_path = dir.path().join("uses_defs.sv");
    fs::write(
        &main_path,
        "`include \"defs.svh\"\nmodule top;\n  nibble_t x;\nendmodule\n",
    )
    .unwrap();

    let mut p = LspProc::spawn();
    p.request(
        "initialize",
        serde_json::json!({
            "capabilities": {},
            "processId": null,
            "rootUri": null, // bypass workspace scan; rely on include resolution
        }),
    );
    p.notify("initialized", serde_json::json!({}));

    let main_uri = Url::from_file_path(&main_path).unwrap().to_string();
    p.notify(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": main_uri,
                "languageId": "systemverilog",
                "version": 1,
                "text": fs::read_to_string(&main_path).unwrap(),
            }
        }),
    );

    // Allow include resolution to register defs.svh.
    std::thread::sleep(Duration::from_millis(50));

    // Definition of `nibble_t` (line 2, char 4 lands inside the identifier).
    let def = p.request(
        "textDocument/definition",
        serde_json::json!({
            "textDocument": { "uri": main_uri },
            "position": { "line": 2, "character": 4 },
        }),
    );
    let result = &def["result"];
    let location = if result.is_array() {
        result.as_array().unwrap()[0].clone()
    } else {
        result.clone()
    };
    assert!(
        location["uri"].as_str().unwrap().contains("defs.svh"),
        "expected defs.svh in: {location}"
    );

    p.shutdown();
}

#[test]
fn rename_and_completion() {
    let mut p = LspProc::spawn();

    p.request(
        "initialize",
        serde_json::json!({
            "capabilities": {},
            "processId": null,
            "rootUri": null,
        }),
    );
    p.notify("initialized", serde_json::json!({}));

    let text = "module top;\n  wire foo;\n  wire bar = foo + 1;\nendmodule\n";
    p.notify(
        "textDocument/didOpen",
        serde_json::json!({
            "textDocument": {
                "uri": "file:///tmp/r.sv",
                "languageId": "systemverilog",
                "version": 1,
                "text": text,
            }
        }),
    );

    // Rename `foo` (line 1, char 7 lands inside the identifier on `wire foo;`).
    let rename = p.request(
        "textDocument/rename",
        serde_json::json!({
            "textDocument": { "uri": "file:///tmp/r.sv" },
            "position": { "line": 1, "character": 7 },
            "newName": "renamed_foo",
        }),
    );
    let edits = &rename["result"]["changes"]["file:///tmp/r.sv"];
    assert!(edits.is_array(), "rename result missing edits: {rename}");
    let edit_arr = edits.as_array().unwrap();
    // Two occurrences in the file: `wire foo;` and `foo + 1`.
    assert_eq!(edit_arr.len(), 2, "expected 2 edits, got {edit_arr:?}");
    for e in edit_arr {
        assert_eq!(e["newText"], "renamed_foo");
    }

    // Completion at end of file after typing "mod" — should include the
    // keyword `module`.
    p.notify(
        "textDocument/didChange",
        serde_json::json!({
            "textDocument": { "uri": "file:///tmp/r.sv", "version": 2 },
            "contentChanges": [{
                "text": format!("{text}mod"),
            }],
        }),
    );
    // Position right after "mod" on the last line. Last line is "mod" at line 4 (0-indexed).
    // text has 4 newlines, so adding "mod" lands on line 4 char 3.
    let comp = p.request(
        "textDocument/completion",
        serde_json::json!({
            "textDocument": { "uri": "file:///tmp/r.sv" },
            "position": { "line": 4, "character": 3 },
        }),
    );
    let items = comp["result"].as_array().unwrap();
    let labels: Vec<&str> = items.iter().filter_map(|i| i["label"].as_str()).collect();
    assert!(labels.iter().any(|l| *l == "module"), "labels: {labels:?}");

    p.shutdown();
}
