# Import resolution corpus (#798)

The compiler and tinox-lsp share one project-local import resolver (`crates/tinox/src/imports.rs`).
Each directory here is a project. Its `case.txt` names the entry file and what both consumers must
agree on:

- `order:` lines list the ordered set of project files, i.e. the order in which the compiler
  merges their declarations. The entry file itself is excluded.
- `output:` lines give the program's output, for valid cases.
- an `error: <file>|<message>` line gives the import error the compiler reports and the language
  server shows in that file.

Consumers:
- `crates/tinox/src/main.rs` (`import_corpus_tests`): the compiler's real merge order.
- `crates/tinox/tests/import_corpus.rs`: `tinox build` with a relative entry path.
- `crates/tinox-lsp/src/main.rs` (`import_corpus_order`): the language server's order.
- `crates/tinox-lsp/tests/imports.rs`: the language server's diagnostics.
