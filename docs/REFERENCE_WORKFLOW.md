# Checked references and release documentation

The parser AST owns source syntax/signatures. `tinox doc` and `tinox reference
<file-or-directory>` project the same documentation model; the JSON export
also includes enum variants and trait declarations. The type checker's symbol
table owns builtin diagnostic signatures. `AnnotationProcessor` owns annotation
targets, argument-count bounds and descriptions. Neither the export nor the
script registers a second set of types or annotations. The LSP continues to
consume compiler parser/typechecker data; no new editor-specific registry is
introduced. `tinox describe` queries resolved APIs through the compiler dependency graph;
its annotation queries use the same `AnnotationProcessor` registry.

`docs/SPEC.md` and the translated HTML explanations supply human context.
`CLAUDE.md` contains project conventions and historical debugging notes; it
is not the compact language reference. Historical package docs describe their
published versions and are never regenerated from current source.

## Current references

With Rust, Python 3.11+, LLVM/clang and the usual runtime development libraries:

```sh
make docs-generate   # rebuild compiler, check/run examples, write current outputs
make docs-check      # repeat checks and fail on stale generated files
```

The generated outputs are `docs/AI_GUIDE.md`, `docs/current/reference.json`,
`docs/current/packages.json`, and `docs/current/guide-size.json`. Commit them
with changes to their inputs. `make check` and the existing CI aggregate include
`docs-check`. `docs-stage` is separate because staging creates new version pages.

The guide's template is `docs/guide/guide.md.in`. Example sources and exact
expected stdout are in `docs/guide/examples/` and `docs/guide/examples.json`.
Every canonical example must appear exactly once in the manifest. Generation
and verification both typecheck, compile and run each example, compare stdout,
and execute requested `@Test` methods. These examples have no network, timing
or external-package dependencies. The accessor example uses annotations instead
of handwritten getter/setter methods. Adding another `.tnx` without declaring
its expected behavior fails the gate.

The guide is limited to 8192 UTF-8 bytes. Its byte count and whitespace-delimited
word count are recorded reproducibly; bytes provide a conservative token upper
bound, not a tokenizer-specific estimate. Current compiler and package versions
are recorded separately: package inventory does not assert universal binary or
source compatibility. The canonical examples establish compiler compatibility
for the syntax they actually exercise.

## Current website listings

`make docs-check` checks the module inventories and anchors and runs
`scripts/website.py` against the root pages `docs.html` (German) and
`docs_en.html` (English). The inventory covers every displayed `<pre>`
listing. Inline code names in tables and prose are reference terms. Put
any new program or multi-line example in a classified listing.

Each listing has a unique `data-example` and a visible localized
`data-label`. Both pages must match `docs/website/examples.json`.
The compiler pin also applies to the runtime summary and to both service
manifests. When changing a version, update all of them together. The
checks compare decoded HTML text with the trusted source before running
any fixture.

- The Hello program comes from the guide and must build, run and match stdout.
- The intentional error in `docs/website/Main.tnx` must produce one type
  mismatch on the documented line with the expected and actual types.
- The complete file sets from `examples/rest_auto` and
  `examples/service_lifecycle` are checked and built in temporary projects.
  Version-matched local overrides of http_server and json keep this offline.
  The documentation gate does not run listeners. Endpoint behavior and
  lifecycle timing belong to the integration suite.
- Fragments, diagrams, pseudocode and configuration excerpts are labeled
  and reviewed in both languages. Their content digests detect edits. They
  do not prove that an isolated excerpt compiles. After human review update
  the corresponding SHA-256 of the UTF-8 decoded text with surrounding
  whitespace stripped. Use `scripts.website.Listings` and
  `scripts.website.digest` to obtain the exact values. The same rule covers
  the translated runtime summaries. Review those against `docs/SPEC.md`,
  `docs/supported-stack.md`, the target selection in `crates/tinox/src/main.rs`
  and the collector implementation in `runtime/runtime.c`.

For a predeployment check, build the compiler with `make docs-check`. Run
the following from the repository root with the actual staged files.

```sh
python3 scripts/website.py --stage /path/to/website
python3 scripts/website.py --stage /path/to/english-only-site --language en
```

The first command requires byte-identical copies of both pages. The
second compares only the English staged page while still verifying both
repository translations. Staged HTML is never executed. The public home
page links to the English file. Deployment and the separate tutorial page
are outside this checkout. The staging gate covers these two documentation
files only. It cannot certify external hosting, later edits on the server
or arbitrary prose. Package documentation under versioned directories
is excluded from this workflow.

## Package release preparation

After deliberately bumping a package version:

```sh
make docs-stage          # stage source/manifest/examples and generate absent pages
make docs-generate       # update current package/version inventory
make docs-release-check  # require matching pages and valid dependency links
make check
```

Review and commit the added pages with the version bump before publishing.
`scripts/publish-stdlib-ext.sh` runs the release documentation preflight before
any upload. This change does not publish packages or modify package versions.

Staging copies the package's `tinox/core/<module>/` content into a temporary
project's `src/`, copies its manifest, and copies editable examples from
`docs/tinox-core/<module>/examples/`. `tinox doc` generates the HTML;
`tinox reference` generates a companion source metadata snapshot. Lexing or
parsing errors prevent publication of a partial export. Generation checks local
dependency links before creating the destination version directory. Dependency
pages are staged first; unresolved dependencies or cycles fail explicitly.

Existing version directories are skipped without modification. An incomplete
existing directory is an error; staging will not repair it by overwriting it.
If an earlier page had examples, missing editable example sources block staging.
Historical examples copied into package pages remain explanatory publication
content; only examples in the canonical manifest are guaranteed executable by
this gate. Source API export is a parser-backed reference, not evidence that
every method or every runtime feature was executed.

Use `tinox reference crates/tinox-core-ext/<module>/tinox/core/<module>` for
on-demand current API queries. File keys are relative and deterministic;
source declaration types retain generics, whereas builtin signatures reflect
the diagnostic model's intentional type erasure and runtime variadic exceptions.
The JSON `schema_version` is independent of the compiler/package versions.
