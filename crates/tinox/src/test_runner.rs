//! `tinox test` (#794): discovery, selection, compilation and reporting.
//!
//! - Discovery: one explicit file, or every `.tnx` under the project's `tests/` and `src/`
//!   (`collect_test_files`); `@Test` methods are found by annotation processing (`collect_tests`).
//! - Selection: exact `--filter Class::method` selectors, applied before anything is compiled.
//! - Registration: each test becomes a `tinox_codegen::TestEntry` (`test_entries`), compiled once
//!   per file into one executable (`compile_test_exe`).
//! - Execution: every test runs in its own process (`TEST_INDEX_FLAG`), so native global state
//!   does not leak between tests.
//! - Reporting: `Reporter` renders the same events as human text or NDJSON.
//!
//! The generated runner entry point lives in `tinox-codegen/src/test_runner.rs`.
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::process::Command;

use tinox_codegen::CodeGen;
use tinox_lexer::Lexer;

use crate::*;

pub(crate) fn run_tests(args: &[String]) {
    let watch_mode = args.iter().any(|a| a == "--watch" || a == "-w");
    let filtered_args: Vec<String> = args.iter()
        .filter(|a| *a != "--watch" && *a != "-w")
        .cloned()
        .collect();

    if watch_mode {
        run_tests_watch(&filtered_args);
        return;
    }
    if !run_tests_once(&filtered_args) {
        std::process::exit(1);
    }
}

fn run_tests_watch(args: &[String]) {
    use notify::{RecursiveMode, Watcher};
    use std::sync::mpsc;

    let watch_dir = if let Some(file) = parse_test_args(args).ok().and_then(|a| a.file) {
        Path::new(file).canonicalize().ok().and_then(|p| p.parent().map(Path::to_path_buf))
    } else {
        find_project_root()
    };
    let Some(watch_dir) = watch_dir else {
        eprintln!("error: cannot determine test watch directory");
        std::process::exit(1);
    };

    eprintln!("\n  Tinox Test Watch\n  Press Ctrl+C to stop\n");
    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res| { let _ = tx.send(res); })
        .expect("watcher");
    // Watch before the first run, including empty suites and future nested files.
    if let Err(e) = watcher.watch(&watch_dir, RecursiveMode::Recursive) {
        eprintln!("error: cannot watch {}: {}", watch_dir.display(), e);
        std::process::exit(1);
    }
    run_tests_once(args);

    loop {
        match rx.recv() {
            Ok(Ok(event)) => {
                let is_tnx = event.paths.iter().any(|p| {
                    p.extension().map(|e| e == "tnx").unwrap_or(false)
                });
                // A new directory may already contain files before the OS
                // attaches its recursive watch; rescan on directory changes too.
                let directory_change = matches!(event.kind,
                    notify::EventKind::Create(notify::event::CreateKind::Folder)
                    | notify::EventKind::Remove(notify::event::RemoveKind::Folder))
                    || (matches!(event.kind, notify::EventKind::Modify(notify::event::ModifyKind::Name(_)))
                        && event.paths.iter().any(|p| p.is_dir() || p.extension().is_none()));
                if is_tnx || directory_change {
                    eprintln!("\n[watch] change detected — re-running tests...");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    while rx.try_recv().is_ok() {}
                    run_tests_once(args);
                }
            }
            Ok(Err(e)) => eprintln!("[watch] error: {}", e),
            Err(_) => break,
        }
    }
}

/// Do not follow symlinks: dependency aliases and directory cycles must not
/// duplicate tests. Propagate I/O errors rather than reporting a partial suite.
fn collect_test_dir(dir: &Path, files: &mut Vec<String>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), e))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("{}: {}", dir.display(), e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| format!("{}: {}", path.display(), e))?;
        if kind.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.starts_with('.') && !matches!(name.as_ref(), "target" | "build" | "dist" | "node_modules") {
                collect_test_dir(&path, files)?;
            }
        } else if kind.is_file() && path.extension().is_some_and(|e| e == "tnx") {
            files.push(path.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

/// Parsed `tinox test` arguments: the single positional test file wherever it
/// sits among the flags, plus exact `--filter Class::method` selectors. Unknown
/// flags and extra positionals are errors, never a silent widening of the
/// selected scope (#585, #582).
struct TestArgs<'a> {
    file: Option<&'a str>,
    filters: Vec<&'a str>,
}

fn parse_test_args(args: &[String]) -> Result<TestArgs<'_>, String> {
    let mut parsed = TestArgs { file: None, filters: Vec::new() };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--list" | "--watch" | "-w" => {}
            "--format" | "--message-format" => {
                i += 1;
                if i >= args.len() { return Err(format!("{a} needs a value")); }
            }
            "--filter" => {
                i += 1;
                let value = args.get(i).ok_or("--filter needs a Class::method value")?;
                parsed.filters.push(value);
            }
            _ if a.starts_with("--format=") || a.starts_with("--message-format=") => {}
            _ if a.starts_with("--filter=") => parsed.filters.push(&a["--filter=".len()..]),
            _ if a.starts_with('-') && a.len() > 1 => return Err(format!("unknown option for `tinox test`: {a}")),
            _ => {
                if let Some(prev) = parsed.file {
                    return Err(format!("only one test file may be given, got `{prev}` and `{a}`"));
                }
                parsed.file = Some(a);
            }
        }
        i += 1;
    }
    for f in &parsed.filters {
        match f.split_once("::") {
            Some((class, method)) if !class.is_empty() && !method.is_empty() && !method.contains("::") => {}
            _ => return Err(format!("--filter expects an exact Class::method selector, got `{f}`")),
        }
    }
    Ok(parsed)
}

fn collect_test_files(args: &[String]) -> Result<Vec<String>, String> {
    if let Some(f) = parse_test_args(args)?.file {
        let path = Path::new(f).canonicalize().map_err(|e| format!("{}: {}", f, e))?;
        return Ok(vec![path.to_string_lossy().into_owned()]);
    }
    let root = find_project_root().ok_or("no tinox.toml found — run from a project directory or pass a file")?;
    let mut files = Vec::new();
    for sub in ["tests", "src"] {
        let dir = root.join(sub);
        match fs::symlink_metadata(&dir) {
            Ok(meta) if meta.is_dir() => collect_test_dir(&dir, &mut files)?,
            Ok(_) => return Err(format!("{} must be a directory, not a file or symlink", dir.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {},
            Err(e) => return Err(format!("{}: {}", dir.display(), e)),
        }
    }
    files.sort();
    files.dedup();
    Ok(files)
}

/// `--format json` / `--message-format=json` for `tinox test`.
fn test_json_mode(args: &[String]) -> bool {
    diagnostics::ndjson(args) || args.windows(2).any(|pair| pair == ["--format", "json"]) || args.iter().any(|a| a == "--format=json")
}

/// Last `max` bytes of captured test output, as lossy UTF-8.
fn tail_output(bytes: &[u8], max: usize) -> String {
    let start = bytes.len().saturating_sub(max);
    String::from_utf8_lossy(&bytes[start..]).into_owned()
}

/// `file:line:column` of a failed `assert` in captured test output (see the runtime's
/// "assertion failed at" panic message).
fn failure_location(output: &str) -> Option<serde_json::Value> {
    let rest = &output[output.find("assertion failed at ")? + "assertion failed at ".len()..];
    let line = rest.lines().next()?;
    let mut parts = line.rsplitn(3, ':');
    let column: u64 = parts.next()?.trim().parse().ok()?;
    let row: u64 = parts.next()?.parse().ok()?;
    Some(serde_json::json!({ "file": parts.next()?, "line": row, "column": column }))
}

/// Why a test failed; `phase` is `compile` or `run`.
struct Failure {
    phase: &'static str,
    message: String,
    exit_code: Option<i32>,
}

/// Counts shared by both output formats.
#[derive(Default)]
struct Summary {
    total: usize,
    passed: usize,
    failed: usize,
    collection_errors: usize,
}

impl Summary {
    fn success(&self, list_only: bool) -> bool {
        self.collection_errors == 0 && self.failed == 0 && (list_only || self.total > 0)
    }
}

/// Human and NDJSON output are two renderings of the same events, so test identity, counts and
/// the exit status cannot drift apart (#794).
struct Reporter {
    json: bool,
    list_only: bool,
}

impl Reporter {
    fn describe(file: &str, t: &tinox_typecheck::annotations::TestInfo) -> serde_json::Value {
        serde_json::json!({
            "file": file, "class": t.class_name, "method": t.method_name,
            "description": t.description, "line": t.line, "column": t.column,
            "case": t.case_index,
        })
    }

    fn collection_error(&self, file: Option<&str>, message: &str) {
        if self.json {
            diagnostics::emit("test-collection-error", serde_json::json!({ "file": file, "message": message }));
        } else if let Some(file) = file {
            eprintln!("error processing {file}: {message}");
        } else {
            eprintln!("error: {message}");
        }
    }

    fn discovered(&self, file: &str, t: &tinox_typecheck::annotations::TestInfo) {
        if self.json {
            diagnostics::emit("test-discovered", Self::describe(file, t));
        } else {
            println!("{}:{}: {} ({}::{})", file, t.line, t.description, t.class_name, t.method_name);
        }
    }

    fn file_started(&self, file: &str, count: usize) {
        if !self.json {
            println!("Running {count} test{} from {file}", if count == 1 { "" } else { "s" });
        }
    }

    fn started(&self, file: &str, t: &tinox_typecheck::annotations::TestInfo) {
        if self.json {
            diagnostics::emit("test-started", Self::describe(file, t));
        }
    }

    fn passed(&self, file: &str, t: &tinox_typecheck::annotations::TestInfo, ms: u64, output: String) {
        if self.json {
            let mut ev = Self::describe(file, t);
            ev["duration_ms"] = ms.into();
            ev["output"] = output.into();
            diagnostics::emit("test-passed", ev);
        } else {
            println!("  PASS  {}", t.description);
        }
    }

    fn failed(&self, file: &str, t: &tinox_typecheck::annotations::TestInfo, ms: u64, failure: &Failure, output: Option<String>) {
        if self.json {
            let mut ev = Self::describe(file, t);
            ev["phase"] = failure.phase.into();
            ev["message"] = failure.message.clone().into();
            if let Some(code) = failure.exit_code {
                ev["exit_code"] = code.into();
            }
            ev["duration_ms"] = ms.into();
            if let Some(output) = output {
                if let Some(location) = failure_location(&output) {
                    ev["failure_location"] = location;
                }
                ev["output"] = output.into();
            }
            diagnostics::emit("test-failed", ev);
        } else {
            println!("  FAIL  {} — {}", t.description, failure.message);
        }
    }

    fn finished(&self, summary: &Summary) {
        let Summary { total, passed, failed, collection_errors } = *summary;
        if self.json {
            diagnostics::emit("test-run-finished", serde_json::json!({
                "total": total, "passed": passed, "failed": failed, "collection_errors": collection_errors,
                "listed_only": self.list_only,
                // Lets an IDE refuse a selected run on an older compiler instead of running the whole file.
                "capabilities": ["filter", "fixtures", "cases"],
                "success": summary.success(self.list_only),
            }));
        } else if self.list_only {
            println!("{total} test{} found", if total == 1 { "" } else { "s" });
        } else {
            println!();
            println!("{total} test{} — {passed} passed, {failed} failed", if total == 1 { "" } else { "s" });
            println!("{collection_errors} collection errors");
            if total == 0 {
                eprintln!("error: no @Test methods found");
            }
        }
    }
}

/// Runs the selected test of a compiled test executable in a fresh process. JSON mode captures
/// the program's output so stdout stays a pure event stream; the human format lets it through.
fn run_test_process(exe: &str, index: usize, capture: bool) -> Result<(std::process::ExitStatus, Option<String>), std::io::Error> {
    let mut command = Command::new(format!("./{exe}"));
    command.args([tinox_codegen::TEST_INDEX_FLAG, &index.to_string()]);
    if capture {
        let o = command.stdin(std::process::Stdio::null()).output()?;
        Ok((o.status, Some(tail_output(&[o.stdout, o.stderr].concat(), 65536))))
    } else {
        Ok((command.status()?, None))
    }
}

fn run_tests_once(args: &[String]) -> bool {
    let reporter = Reporter { json: test_json_mode(args), list_only: args.iter().any(|a| a == "--list") };
    let mut summary = Summary::default();
    let source_files = match collect_test_files(args) {
        Ok(files) if !files.is_empty() => files,
        found => {
            summary.collection_errors += 1;
            if reporter.json {
                let message = found.err().unwrap_or_else(|| "no test files found".to_string());
                reporter.collection_error(None, &message);
                reporter.finished(&summary);
            } else {
                match found {
                    Err(e) => eprintln!("error discovering tests: {e}"),
                    Ok(_) => eprintln!("error: no test files found — run from a project directory or pass a file"),
                }
            }
            return false;
        }
    };

    let filters: Vec<String> = parse_test_args(args).map(|a| a.filters.iter().map(|f| f.to_string()).collect()).unwrap_or_default();
    let mut matched_filters: HashSet<String> = HashSet::new();

    for source_path in &source_files {
        let test_entries = match collect_tests(source_path) {
            Ok(t) => t,
            Err(e) => {
                reporter.collection_error(Some(source_path), &e);
                summary.collection_errors += 1;
                continue;
            }
        };
        // Exact selectors drop everything else before anything is compiled or run.
        let test_entries: Vec<_> = if filters.is_empty() {
            test_entries
        } else {
            test_entries.into_iter().filter(|t| {
                let id = format!("{}::{}", t.class_name, t.method_name);
                let hit = filters.contains(&id);
                if hit { matched_filters.insert(id); }
                hit
            }).collect()
        };
        if test_entries.is_empty() { continue; }

        // Discovery mode: report what exists without compiling or running anything.
        if reporter.list_only {
            for t in &test_entries {
                summary.total += 1;
                reporter.discovered(source_path, t);
            }
            continue;
        }

        reporter.file_started(source_path, test_entries.len());
        // Compile once per source file, then execute each method in a fresh
        // process so mutable statics, native globals and startup state stay isolated.
        let exe = format!(".tinox_test_{}_{}", std::process::id(), summary.total + 1);
        let mut compilation = None;
        for (index, t) in test_entries.iter().enumerate() {
            summary.total += 1;
            reporter.started(source_path, t);
            let started = std::time::Instant::now();
            let result = compilation.get_or_insert_with(|| compile_test_exe(source_path, &test_entries, &exe));
            let ms = || started.elapsed().as_millis() as u64;
            if let Err(e) = result {
                let failure = Failure { phase: "compile", message: format!("compile error: {e}"), exit_code: None };
                reporter.failed(source_path, t, ms(), &failure, None);
                summary.failed += 1;
                continue;
            }
            match run_test_process(&exe, index, reporter.json) {
                Ok((status, output)) if status.code() == Some(tinox_codegen::TEST_EXIT_PASSED) => {
                    reporter.passed(source_path, t, ms(), output.unwrap_or_default());
                    summary.passed += 1;
                }
                Ok((status, output)) => {
                    let code = status.code().unwrap_or(-1);
                    let failure = Failure { phase: "run", message: format!("exit code {code}"), exit_code: Some(code) };
                    reporter.failed(source_path, t, ms(), &failure, output);
                    summary.failed += 1;
                }
                Err(e) => {
                    let failure = Failure { phase: "run", message: e.to_string(), exit_code: None };
                    reporter.failed(source_path, t, ms(), &failure, None);
                    summary.failed += 1;
                }
            }
        }
        let _ = fs::remove_file(&exe);
        let _ = fs::remove_file(format!("{exe}.ll"));
    }

    for unmatched in filters.iter().filter(|f| !matched_filters.contains(*f)) {
        reporter.collection_error(None, &format!("--filter `{unmatched}` matched no @Test method (expected Class::method)"));
        summary.collection_errors += 1;
    }

    reporter.finished(&summary);
    summary.success(reporter.list_only)
}

/// Parse a file and return all @Test entries without compiling.
fn collect_tests(path: &str) -> Result<Vec<tinox_typecheck::annotations::TestInfo>, String> {
    let source = build_cache::read_to_string(path)
        .map_err(|e| format!("cannot read: {e}"))?;
    let mut lexer = Lexer::new(&source);
    let tokens = lexer.tokenize().map_err(|e| format!("lex error: {e:?}"))?;
    let mut parser = tinox_parser::Parser::new(tokens);
    let mut ast = parser.parse().map_err(|e| format!("parse error: {e:?}"))?;
    check_one_type_per_file(&ast.decls, Path::new(path))?;
    check_no_top_level_fn(&ast.decls, Path::new(path))?;
    check_namespace_path_matches(&ast.decls, Path::new(path))?;
    let base = Path::new(path).parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut visited = HashSet::new();
    if let Ok(c) = Path::new(path).canonicalize() { visited.insert(c); }
    let (dep_dirs, missing_deps) = load_dep_dirs(&base)?;
    resolve_imports(&mut ast, &base, Path::new(path), &mut visited, &dep_dirs, &missing_deps)
        .map_err(|e| format!("import error: {e}"))?;
    check_explicit_imports(Path::new(path), &dep_dirs, &missing_deps)?;
    synthesize_accessors(&mut ast, path)?;
    let result = tinox_typecheck::annotations::process_annotations(&ast);
    Ok(result.test_entries)
}

/// Registration: the selected tests with their `@Case` arguments and their class's
/// `@BeforeEach` / `@AfterEach` hooks, in declaration order.
fn test_entries(
    tests: &[tinox_typecheck::annotations::TestInfo],
    hooks: &[tinox_typecheck::annotations::TestHookInfo],
) -> Vec<tinox_codegen::TestEntry> {
    let hooks_of = |class: &str, after: bool| -> Vec<String> {
        hooks.iter().filter(|h| h.class_name == class && h.after == after).map(|h| h.method_name.clone()).collect()
    };
    tests.iter().map(|t| tinox_codegen::TestEntry {
        class: t.class_name.clone(),
        method: t.method_name.clone(),
        args: t.case_args.iter().map(|l| match l {
            tinox_parser::Literal::Integer(v) => tinox_codegen::TestArg::Int(*v),
            tinox_parser::Literal::Float(v) => tinox_codegen::TestArg::Float(*v),
            tinox_parser::Literal::Bool(v) => tinox_codegen::TestArg::Bool(*v),
            tinox_parser::Literal::String(v) => tinox_codegen::TestArg::Str(v.clone()),
            other => unreachable!("@Case literal {other:?} rejected by annotation validation"),
        }).collect(),
        before: hooks_of(&t.class_name, false),
        after: hooks_of(&t.class_name, true),
    }).collect()
}

/// Compile one executable for a file, selecting its Bool-returning test at runtime.
fn compile_test_exe(source: &str, tests: &[tinox_typecheck::annotations::TestInfo], exe: &str) -> Result<(), String> {
    let src = build_cache::read_to_string(source)
        .map_err(|e| format!("cannot read: {e}"))?;

    let mut lexer = Lexer::new(&src);
    let tokens = lexer.tokenize().map_err(|e| format!("lex: {e:?}"))?;
    let mut parser = tinox_parser::Parser::new(tokens);
    let mut ast = parser.parse().map_err(|e| format!("parse: {e:?}"))?;
    check_one_type_per_file(&ast.decls, Path::new(source))?;
    check_no_top_level_fn(&ast.decls, Path::new(source))?;
    check_namespace_path_matches(&ast.decls, Path::new(source))?;
    // Source locations for debug info and runtime messages (a failed `assert` names its line).
    stamp_file_identity(&mut ast.decls, Path::new(source));

    let base = Path::new(source).parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut visited = HashSet::new();
    if let Ok(c) = Path::new(source).canonicalize() { visited.insert(c); }
    let inputs = ProjectInputs::for_source(source)?;
    let (dep_dirs, missing_deps) = inputs.dependencies()?;
    resolve_imports(&mut ast, &base, Path::new(source), &mut visited, &dep_dirs, &missing_deps)?;
    check_explicit_imports(Path::new(source), &dep_dirs, &missing_deps)?;
    synthesize_accessors(&mut ast, source)?;
    tinox_parser::assign_node_ids(&mut ast);

    let mut tc = tinox_typecheck::TypeChecker::new();
    tc.check(&ast).map_err(|e| format!("type error:\n{e}"))?;
    let (iface, impls) = tc.interface_info();

    let mut ann = tinox_typecheck::annotations::process_annotations(&ast);
    let test_hooks = std::mem::take(&mut ann.test_hooks);

    let route_entries = ann.route_entries.iter().map(|r| tinox_codegen::RouteEntry {
        http_method: r.method.clone(), path: r.path.clone(),
        class_name: r.class_name.clone(), method_name: r.method_name.clone(),
        status_code: r.status_code, produces: r.produces.clone(),
        consumes: r.consumes.clone(), auth_type: r.auth_type.clone(),
        oidc_roles: r.oidc_roles.clone(),
        blocking: r.blocking,
        is_static: r.is_static,
        params: convert_route_params(&r.params),
        return_type: r.return_type.clone(),
    }).collect();
    let di_components = ann.di_components.iter().map(|c| tinox_codegen::DiComponentInfo {
        class_name: c.class_name.clone(),
        scope: match c.scope {
            tinox_typecheck::annotations::DiScope::Application => tinox_codegen::DiScope::Application,
            tinox_typecheck::annotations::DiScope::Startup => tinox_codegen::DiScope::Startup,
            tinox_typecheck::annotations::DiScope::HttpRequest => tinox_codegen::DiScope::HttpRequest,
        },
        inject_fields: c.inject_fields.iter().map(|f| tinox_codegen::DiInjectField {
            field_name: f.field_name.clone(), field_type: f.field_type.clone(), provider_class: f.provider_class.clone(), qualifier: f.qualifier.clone(),
        }).collect(),
    }).collect();
    let config_fields = ann.config_fields.iter().map(|f| tinox_codegen::ConfigFieldInfo {
        class_name: f.class_name.clone(), field_name: f.field_name.clone(),
        config_key: f.config_key.clone(), field_llvm_type: f.field_llvm_type.clone(),
        has_default: f.has_default,
    }).collect();
    let cli_commands = ann.cli_commands.iter().map(|c| tinox_codegen::CliCommandInfo {
        class_name: c.class_name.clone(), cmd_name: c.cmd_name.clone(),
        description: c.description.clone(), version: c.version.clone(),
        options: c.options.iter().map(|o| tinox_codegen::CliOptionInfo {
            field_name: o.field_name.clone(), names: o.names.clone(),
            description: o.description.clone(), required: o.required,
            field_type: o.field_type.clone(),
        }).collect(),
        arguments: c.arguments.iter().map(|a| tinox_codegen::CliArgumentInfo {
            field_name: a.field_name.clone(), index: a.index,
            description: a.description.clone(), required: a.required,
            field_type: a.field_type.clone(),
        }).collect(),
    }).collect();

    let sensitive_fields = ann.sensitive_fields.iter().map(|f| tinox_codegen::LogMaskFieldInfo {
        class_name: f.class_name.clone(), field_name: f.field_name.clone(),
    }).collect();
    let masked_fields = ann.masked_fields.iter().map(|f| tinox_codegen::LogMaskFieldInfo {
        class_name: f.class_name.clone(), field_name: f.field_name.clone(),
    }).collect();

    let mut cg = CodeGen::new();
    cg.set_local_gc(native_collector()? == Collector::Tinox);
    cg.set_expr_value_types(tc.expr_value_types());
    cg.set_semantic_facts(tc.semantic_facts());
    cg.set_interface_info(iface, impls);
    let do_not_serialize_fields: Vec<tinox_codegen::LogMaskFieldInfo> = ann.do_not_serialize_fields
        .iter()
        .map(|f| tinox_codegen::LogMaskFieldInfo {
            class_name: f.class_name.clone(),
            field_name: f.field_name.clone(),
        })
        .collect();
    cg.set_error_map(ann.error_maps.clone());
    cg.set_security_policy(ann.security_policy.clone());
    cg.set_annotation_info(tinox_codegen::AnnotationInfo {
        inline_fns: ann.inline_functions,
        inline_meths: ann.inline_methods,
        routes: route_entries,
        di_components,
        log_classes: ann.log_classes,
        config_fields,
        cli_commands,
        sensitive_fields,
        masked_fields,
        do_not_serialize_fields,
        json_serializable_classes: ann.json_serializable_classes,
        metric_entries: vec![],
        transactional_methods: ann.transactional_methods,
    });
    let entity_entries_test: Vec<tinox_codegen::EntityEntry> = ann.entity_entries
        .iter()
        .map(|e| tinox_codegen::EntityEntry {
            class_name: e.class_name.clone(),
            table_name: e.table_name.clone(),
            fields: e.fields.iter().map(|f| tinox_codegen::EntityFieldEntry {
                field_name: f.field_name.clone(),
                column_name: f.column_name.clone(),
                is_id: f.is_id,
                is_generated: f.is_generated,
                not_null: f.not_null,
                field_llvm_type: f.field_llvm_type.clone(),
                nullable: f.nullable,
                enum_name: f.enum_name.clone(),
            }).collect(),
        })
        .collect();
    cg.set_entity_entries(entity_entries_test);
    let db_cfg_test = &inputs.manifest.database;
    cg.set_db_url(db_cfg_test.as_ref().map(|c| c.url.clone()));
    cg.set_db_pool_size(db_cfg_test.as_ref().map(|c| c.pool as i64).unwrap_or(5));
    cg.set_migration_payload(test_migration_payload(db_cfg_test.as_ref()).map_err(|e| format!("changelog: {e}"))?);
    cg.set_test_entries(test_entries(tests, &test_hooks));
    cg.gen(&ast).map_err(|e| format!("codegen: {e:?}"))?;
    cg.check_undefined_callees()
        .map_err(|e| format!("codegen: {}", e.errors.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")))?;

    let ir = cg.into_ir();
    let ir_path = format!("{exe}.ll");
    fs::write(&ir_path, ir).map_err(|e| format!("write IR: {e}"))?;
    Ok(compile_ll_to_exe(&ir_path, exe, OptLevel::Debug, &inputs, true)?)
}

