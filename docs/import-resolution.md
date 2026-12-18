# Project-local import resolution (#798)

The compiler and the language server use one resolver for project source:
`crates/tinox/src/imports.rs`. The compiler uses it from `main.rs`, and `tinox-lsp` uses it through
the `tinox` library.

## Rules

1. **Where an import is looked up.** `import a.b.C` is looked up relative to the importing file's
   directory first. If that fails, it is looked up below the nearest `tinox.toml`'s `src/`, then
   `tests/`, then the manifest directory itself. A directory module that is the importing file's
   own directory is used only when no other root resolves the import (Bug 514).
2. **File versus directory.** A single file `C.tnx` wins over a directory module `C/`. A directory
   module brings in every `.tnx` file directly inside it, in sorted order. An existing module
   directory without `.tnx` files is an error.
3. **Same-namespace siblings.** Files in the same directory that declare a type in the same
   `namespace` are visible without an import.
4. **What the caller handles.** Anything that is not project source is resolved by the caller:
   installed packages, then `tinox.core.*`.
5. **Order.** A program's project files are merged in this order: for each file, its imports
   (source order, depth first), then its siblings, then the file itself. This means imported
   declarations precede their users, which the interface upcast check relies on.
   `imports::project_order` lists exactly this order.
6. **Identity.** All paths are canonical, so a file reached through two spellings is merged once.

## Shared corpus

`tests/fixtures/import_corpus/` covers siblings, nested directories, ambiguous imports (file
versus directory, relative versus project root), namespace paths with an interface upcast, and
an invalid import in a second file. Four consumers check it:

- the compiler's real merge order (`main.rs`, `import_corpus_tests`);
- `tinox build` with relative and bare entry paths (`crates/tinox/tests/import_corpus.rs`);
- the language server's order (`tinox-lsp`, `import_corpus_order`);
- the language server's diagnostics and refresh (`crates/tinox-lsp/tests/imports.rs`).

## Language server behaviour

- **Unsaved buffers.** Open buffers are read instead of the files on disk.
- **Unresolvable imports.** An import that resolves to nothing gets the compiler's message
  (`Cannot resolve import 'x/Y.tnx': file not found`, code `TINOX-IMPORT`) at the import.
- **Edits.** Editing an open file re-analyses every open document that consists of it, through
  direct or transitive imports or as a same-namespace sibling.
- **Files on disk.** Creating or deleting a `.tnx` file (`workspace/didChangeWatchedFiles`,
  registered when the client supports dynamic registration) re-analyses all open documents.

## Fixed along the way

Two bugs affected the compiler when the entry path was not absolute:

- `tinox build src/demo/Main.tnx`, for a namespaced entry, merged the entry a second time as its
  own sibling. The result was the error "class name 'Main' is defined by two different classes".
- `tinox build Main.tnx`, run from the file's own directory, found neither siblings nor
  project-root imports, because the parent of a bare file name is the empty path.

## Warm workspace lookup

The benchmark is `scripts/lsp_import_bench.py`. It uses 201 files: 40 namespace packages of
5 types, chained by imports, with the entry's closure covering the whole workspace. It reports the
didSave → publishDiagnostics round trip after warm-up, with 40 rounds per run, on the same machine
with the two binaries run alternately:

| tinox-lsp | Warm median | Warm p90 |
| --- | --- | --- |
| before (develop 78e4e00e) | 4.15–4.21 ms | 4.25–4.58 ms |
| after | 3.93–3.98 ms | 4.17–4.26 ms |

A first version of the shared walk read and parsed every sibling twice: once to check its
namespace, and once to merge it. That version measured 8.0 ms. The walk now parses each file once.
