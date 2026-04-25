# sv-lsp

A SystemVerilog Language Server, built for IDE-grade responsiveness.

The OSS landscape for SystemVerilog tooling is thin: Verible is a great
linter/formatter but has no type model, `svls` is in maintenance mode,
`veridian` was abandoned over the language's complexity, and `svlangserver`
is a ctags wrapper. Commercial DVT Eclipse is excellent but costs
$2k+/seat/year. `sv-lsp` is an attempt to give the OSS hardware ecosystem
a real LSP — the kind of IDE experience C++/Rust users take for granted.

## Architecture

A two-tier hybrid pipeline behind the LSP surface:

```
                editor (VS Code, Vim, Emacs, …)
                              │
                       LSP / JSON-RPC
                              │
              ┌───────── sv-lsp-server ─────────┐
              │  tower-lsp + tokio              │
              │  request routing, cancellation  │
              └────────────┬────────────────────┘
                           │
        ┌──────────────────┼─────────────────────┐
        │ Fast tier        │ Slow tier (planned) │
        │ tree-sitter-sv   │ slang (cxx FFI)     │
        │  • CST           │  • elaboration      │
        │  • symbols       │  • type inference   │
        │  • syntax diag   │  • semantic diag    │
        │  • incremental   │  • UVM macros       │
        └──────────────────┴─────────────────────┘
                           │
              ┌─────── sv-index ─────────┐
              │  hash-keyed query cache  │
              └──────────────────────────┘
                           │
              ┌─────── sv-vfs ───────────┐
              │  files, .f filelist      │
              └──────────────────────────┘
```

The fast tier (tree-sitter) keeps the editor responsive on every keystroke.
The slow tier (slang via FFI) is reserved for full elaboration — type
inference, parameter specialisation, package resolution. Both feed a
content-hash-keyed query cache (a stand-in for `salsa` until the API
churn settles).

The fast/slow split mirrors `rust-analyzer`'s salsa model. Semantic work
is something we deliberately do not reinvent — slang already implements
~1300 pages of IEEE 1800-2017, and recreating that is a 5-year project
on its own.

## Features (current)

| Capability | Status |
|---|---|
| Syntax highlighting / CST | ✅ tree-sitter-systemverilog 0.3 |
| Diagnostics | ✅ syntax errors from `ERROR` / `MISSING` nodes |
| Document symbols | ✅ module / interface / package / class / function / task / typedef |
| Workspace symbols | ✅ recursive scan, container path (`pkg::C::method`) |
| Go-to-definition | ✅ same-file, cross-file, and package-qualified `pkg::T` |
| Find references | ✅ workspace-wide, comment/string aware |
| Hover | ✅ markdown with declaration line + symbol kind |
| Rename | ✅ `WorkspaceEdit` across all referencing files |
| Completion | ✅ workspace symbols + 130 SV keywords, prefix-matched |
| Port / parameter / signal symbols | ✅ extracted from CST, scoped to module body |
| `.f` filelist parsing | ✅ `+incdir+`, `+define+`, `-y`, `-v`, `+libext+` |
| `` `include `` resolution | ✅ relative to source file |
| `didChangeWatchedFiles` | ✅ workspace map stays fresh |

## Roadmap

- **v0.5** — wire `+incdir+` from `.f` files into the include resolver,
  proper Unicode/escaped identifiers, true incremental parsing via
  `InputEdit`.
- **v0.6** — slang FFI: real semantic diagnostics, type inference for
  hover, `pkg::*` import resolution, parameterised class specialisation.
- **v0.7** — UVM macro expansion with source mapping, signature help,
  semantic tokens, inlay hints (resolved parameter values).
- **v1.0** — production-ready on OpenTitan / CVA6 / BlackParrot scale,
  rename refactoring with scope awareness.

## Layout

```
crates/
  sv-lsp-server/   tower-lsp entry point, request handlers
  sv-syntax/       tree-sitter wrapper, symbols, syntax diagnostics, includes
  sv-semantic/     trait stub for slang FFI (lands in v0.6)
  sv-index/        hash-keyed query cache
  sv-vfs/          virtual filesystem, .f filelist parser
editors/
  vscode/          VS Code client extension (TypeScript)
scripts/
  smoke-test.sh    portable initialize + definition smoke test
```

## Build

```sh
cargo build --workspace
cargo test  --workspace        # 24+ tests, ~1s
./scripts/smoke-test.sh target/debug/sv-lsp
```

The Rust toolchain is pinned in `rust-toolchain.toml` (1.86). The
tree-sitter-systemverilog grammar is fetched from crates.io — no
submodules to vendor.

## Editor setup

### VS Code

```sh
cd editors/vscode
npm install
npm run compile
# F5 in VS Code, or symlink the directory into ~/.vscode/extensions/
```

By default the extension looks for `sv-lsp` on `PATH`. Override via the
`sv-lsp.serverPath` setting.

### Neovim (built-in LSP)

```lua
vim.lsp.start({
  name = 'sv-lsp',
  cmd  = { 'sv-lsp' },
  filetypes = { 'systemverilog', 'verilog' },
  root_dir = vim.fs.root(0, { '.git', 'filelist.f' }),
})
```

### Emacs (lsp-mode)

```elisp
(add-to-list 'lsp-language-id-configuration '(verilog-mode . "systemverilog"))
(lsp-register-client
 (make-lsp-client :new-connection (lsp-stdio-connection "sv-lsp")
                  :major-modes '(verilog-mode)
                  :server-id 'sv-lsp))
```

## Why another SystemVerilog LSP?

Existing OSS efforts each stop at a different cliff:

- **Verible** is a beautiful linter/formatter but has no type model and
  its LSP barely supports definition/references.
- **svls** is essentially an `svlint` wrapper — diagnostics only.
- **veridian** tried to bind slang from Rust, hit the FFI surface, and
  was abandoned.
- **svlangserver** is ctags + regex with no semantic awareness.

`sv-lsp` learns from each: keep slang as the eventual semantic backend
(without rewriting it), ship a fast pure-Rust tier so the editor never
stutters, and use salsa-style incremental queries to bound recomputation
on large codebases (think OpenTitan, CVA6, BlackParrot).

## Status

Pre-alpha. The skeleton works end-to-end and the test suite covers all
shipped features, but full semantic accuracy requires v0.6 (slang FFI).
Until then, navigation is best-effort and based on lexical/CST symbol
extraction — fine for ~95% of jump-to-definition cases, imperfect for
parameter-dependent types and UVM-heavy code.

Issues, ideas, and grammar edge cases welcome.

## License

Dual-licensed under MIT or Apache-2.0, at your option.
