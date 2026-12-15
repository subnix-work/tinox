use std::collections::{HashMap, HashSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tinox_codegen::CodeGen;
use tinox_lexer::Lexer;
use tinox_parser::{DeclKind, Formatter, Parser};

mod callgraph;
mod dap;
mod contract;
mod dockerfile;
mod migrate;
mod schema_diff;
mod migrate_xml;
mod exception_migration;
mod i18n;
mod semicolon_migration;
mod db_new;
use dockerfile::{generate_dockerfile, DEFAULT_CONTAINER_UID};
mod pm;
mod reference;

mod runtime_cache;
mod build_cache;
mod native;
mod describe;
mod explain;
mod diagnostics;
use tinox_common::diagnostic::Failure;

fn main() {
    // Run the compiler on a thread with a large stack. The parser, type checker
    // and code generator all recurse over the AST, so deeply nested (or maliciously
    // deep) input can overflow the default 8 MB main-thread stack. A 512 MB stack
    // pushes the safe nesting depth far beyond any real program; the parser's own
    // MAX_RECURSION_DEPTH guard rejects the truly pathological case with a clean
    // error before even this stack is exhausted.
    let child = std::thread::Builder::new()
        .stack_size(512 * 1024 * 1024)
        .spawn(run)
        .expect("failed to spawn compiler thread");
    // Propagate a panic in the worker as a non-zero exit (no double-panic noise).
    if child.join().is_err() {
        std::process::exit(101);
    }
}

fn run() {
    let args: Vec<String> = env::args().collect();

    if args.len() < 2 {
        print_help();
        return;
    }

    match args[1].as_str() {
        "new"   => new_project(&args[2..]),
        "build" => build(&args[2..]),
        "docker" => docker_build(&args[2..]),
        "run"   => run_file(&args[2..]),
        "dev"   => dev_mode(&args[2..]),
        "test"  => run_tests(&args[2..]),
        "dap"   => dap::run(&args[2..]),
        "doc"   => gen_docs(&args[2..]),
        "reference" => {
            if let Err(e) = reference::run(&args[2..]) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        "graph" => gen_call_graph(&args[2..]),
        "migrate-exceptions" => {
            if let Err(e) = exception_migration::run(&args[2..]) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        "migrate-semicolons" => {
            if let Err(e) = semicolon_migration::run(&args[2..]) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        "i18n" => {
            if let Err(e) = i18n::run(&args[2..]) {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        "db" => db_command(&args[2..]),
        "contract" => gen_api_contract(&args[2..]),
        "check"   => check(&args[2..]),
        "describe" => describe::run(&args[2..]),
        "explain" => explain::run(&args[2..]),
        "fmt"     => fmt(&args[2..]),
        "repl"    => repl(),
        "sources" => {
            if let Err(e) = pm::cmd_sources() {
                eprintln!("error: {e}");
                std::process::exit(1);
            }
        }
        "install" => {
            if !pm::cmd_install(&args[2..]) {
                std::process::exit(1);
            }
        }
        "add"     => pm::cmd_add(&args[2..]),
        "package" | "publish" => {
            if let Some(root) = pm::find_project_root() {
                if let Err(e) = pm::check_publishable(&root) {
                    eprintln!("error: {e}");
                    std::process::exit(1);
                }
            }
            if args[1] == "package" { pm::cmd_package(); }
            else { pm::cmd_publish(&args[2..]); }
        },
        "search"  => pm::cmd_search(&args[2..]),
        "help" | "--help" | "-h" => print_help(),
        "--version" | "-V" => println!("tinox {}", env!("CARGO_PKG_VERSION")),
        _ => {
            eprintln!("Unknown command: {}", args[1]);
            print_help();
        }
    }
}

fn print_help() {
    println!("Tinox Compiler v{}", env!("CARGO_PKG_VERSION"));
    println!();
    println!("Usage:");
    println!("  tinox new <name>           Create a new Tinox project");
    println!("  tinox build --force        Rebuild even when the executable is up to date");
    println!("  tinox run --force          Rebuild before running");
    println!("  tinox build [file]         Compile to an executable (uses tinox.toml if no file)");
    println!("  tinox docker               Build a minimal Docker image (needs [docker] in tinox.toml)");
    println!("  tinox docker --tag n:t     Build the image under an explicit name:tag");
    println!("  tinox docker --source-build  Compile inside the pinned builder image (multi-stage, no host libc dependency)");
    println!("  tinox i18n extract [--out f] [path...]  Collect tr()/trc()/trn() texts into a gettext .pot template");
    println!("  tinox run   [file]         Compile and run (uses tinox.toml if no file)");
    println!("  tinox dev   [file]         Dev mode: hot-reload on file changes");
    println!("  tinox test  [file]         Run all @Test-annotated methods");
    println!("  tinox dap [--check|--launch-json [exe]]  Debug adapter: gdb --interpreter=dap with Tinox defaults");
    println!("  tinox test --watch         Re-run tests on file changes (TDD mode)");
    println!("  tinox doc   [--open]       Generate HTML documentation in docs/");
    println!("  tinox reference [path]     Export compiler reference metadata as JSON");
    println!("  tinox graph [file]         Generate a Mermaid call-graph diagram in docs/");
    println!("  tinox db <command>         Schema changelog: new, update, status, baseline, generate, diff, rollback, validate, update-sql, release-lock");
    println!("  tinox contract [file]      Print the validated REST API as OpenAPI YAML");
    println!("  tinox check [file]         Type-check without compiling");
    println!("  tinox explain --bootstrap [file]  Explain generated wiring (--json)");
    println!("  tinox describe <Symbol>    Describe a resolved API (--json, --member name)");
    println!("  tinox check/build --json    Emit versioned JSON diagnostics on stdout");
    println!("  tinox check/build/test --message-format=json  Line-delimited JSON events (test: --list, --format json)");
    println!("  tinox fmt   <file>         Format a Tinox file (print to stdout)");
    println!("  tinox fmt --write <file>   Format a Tinox file in place");
    println!("  tinox repl                 Start interactive REPL");
    println!("  tinox sources                    Inspect installed/local dependency sources");
    println!("  tinox install              Download and install all dependencies");
    println!("  tinox install --update     Re-pin tinox.lock instead of verifying against it");
    println!("  tinox add <g> <a> <v> <u>  Add a dependency and install it");
    println!("  tinox package              Pack src/ into <name>-<version>.tar.gz");
    println!("  tinox publish              Pack and upload to a registry (needs [package] group + TINOX_CENTRAL_ADMIN_KEY)");
    println!("  tinox search <query>       Search a registry's package catalog");
    println!("  tinox --version            Print the compiler version");
    println!("  tinox help                 Show this help message");
}

/// The scaffolded project's file contents — `(tinox.toml, src/Main.tnx,
/// test class name, tests/{test class name}.tnx)`. Pure/pathless so it's
/// unit-testable without touching the filesystem or CWD (`new_project`
/// below writes these to disk relative to CWD, which isn't safely
/// testable in a parallel test binary).
///
/// Both `src/Main.tnx` (`class Main { fnc main() -> Int32 { ... } }`) and
/// the entry point (`class Main` in a file literally named `Main.tnx`)
/// follow the one-class-per-file rule and the mandatory class-qualified
/// entry point (#149) — a bare top-level `fn main()` (this scaffold's
/// pre-v2.0.0 shape) is now a hard compile error (#155). The test
/// scaffold's file name likewise has to match its `class {name}Tests`
/// declaration (#159).
fn new_project_files(name: &str) -> (String, String, String, String) {
    let toml = format!(
        "[package]\ncompiler = \"{}\"\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"\"\nentry = \"src/Main.tnx\"\n",
        pm::COMPILER_VERSION
    );
    let main_tnx = format!(
        "class Main\n{{\n    fnc main() -> Int32\n    {{\n        println(\"Hello from {name}!\")\n        return 0\n    }}\n}}\n"
    );
    let test_class = format!("{name}Tests");
    let test_tnx = format!(
        "class {test_class}\n{{\n    @Test(\"example test\")\n    fn testExample() -> Bool\n    {{\n        return 1 + 1 == 2\n    }}\n}}\n"
    );
    (toml, main_tnx, test_class, test_tnx)
}

fn new_project(args: &[String]) {
    let name = match args.first() {
        Some(n) => n.clone(),
        None => {
            eprintln!("Error: Project name required. Usage: tinox new <name>");
            return;
        }
    };

    if name.is_empty() || name.contains('/') || name.contains('\\') {
        eprintln!("Error: Invalid project name '{}'", name);
        return;
    }

    let root = PathBuf::from(&name);
    if root.exists() {
        eprintln!("Error: '{}' already exists", name);
        return;
    }

    let src_dir = root.join("src");
    let tests_dir = root.join("tests");

    let create = |path: &PathBuf| -> bool {
        if let Err(e) = fs::create_dir_all(path) {
            eprintln!("Error creating {}: {}", path.display(), e);
            return false;
        }
        true
    };

    let write_file = |path: &PathBuf, content: &str| -> bool {
        if let Err(e) = fs::write(path, content) {
            eprintln!("Error writing {}: {}", path.display(), e);
            return false;
        }
        true
    };

    if !create(&src_dir) || !create(&tests_dir) { return; }

    let (toml, main_tnx, test_class, test_tnx) = new_project_files(&name);
    let gitignore = ".tinox/\n*.tinox-build/\n";

    if !write_file(&root.join("tinox.toml"), &toml) { return; }
    if !write_file(&root.join(".gitignore"), gitignore) { return; }
    if !write_file(&src_dir.join("Main.tnx"), &main_tnx) { return; }
    if !write_file(&tests_dir.join(format!("{test_class}.tnx")), &test_tnx) { return; }

    println!("Created project '{name}'");
    println!("  {name}/tinox.toml");
    println!("  {name}/src/Main.tnx");
    println!("  {name}/tests/{test_class}.tnx");
    println!();
    println!("Get started:");
    println!("  cd {name}");
    println!("  tinox run");
}

fn fmt(args: &[String]) {
    let (write_mode, file_arg) = if args.first().map(|s| s.as_str()) == Some("--write") {
        (true, args.get(1))
    } else {
        (false, args.first())
    };

    let input_file = match file_arg {
        Some(f) => f,
        None => {
            eprintln!("Error: No input file specified");
            return;
        }
    };

    let source = match build_cache::read_to_string(input_file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read '{}': {}", input_file, e);
            return;
        }
    };

    // The file must parse (reported like any other compiler diagnostic), but the
    // formatting itself is layout-only: it keeps every token and comment.
    let formatted = (|| -> Result<String, Failure> {
        let mut lexer = Lexer::new(&source);
        let tokens = lexer
            .tokenize()
            .map_err(|errors| Failure::errors(errors, "lex", Some(input_file)))?;
        Parser::new(tokens)
            .parse()
            .map_err(|bag| Failure::errors(bag.errors, "parse", Some(input_file)))?;
        tinox_parser::format_source(&source)
            .map_err(|errors| Failure::errors(errors, "lex", Some(input_file)))
    })();
    let formatted = match formatted {
        Ok(f) => f,
        Err(failure) => {
            diagnostics::finish(args, Err(failure));
            return;
        }
    };

    if write_mode {
        if let Err(e) = fs::write(input_file, &formatted) {
            eprintln!("error: cannot write '{}': {}", input_file, e);
            std::process::exit(1);
        }
    } else {
        print!("{}", formatted);
    }
}

/// Returns the entry `.tnx` file for the current project.
/// Read `entry` from the nearest `tinox.toml`'s `[package]` section, if present.
fn read_project_entry(content: &str) -> Option<String> {
    let mut in_package = false;
    for line in content.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if !in_package { continue; }
        if let Some(rest) = line.strip_prefix("entry") {
            let rest = rest.trim();
            if let Some(rest) = rest.strip_prefix('=') {
                let entry = rest.trim().trim_matches('"').to_string();
                if !entry.is_empty() {
                    return Some(entry);
                }
            }
        }
    }
    None
}

/// The entry files to try, in order, for a project whose `tinox.toml` is
/// `content`. An explicitly declared `[package] entry` is the ONLY
/// candidate -- if it's wrong, `resolve_entry_file` says so rather than
/// quietly building some other file.
///
/// Split out of `resolve_entry_file` purely so it can be tested: that
/// function reads `current_dir()` and touches the filesystem, this is the
/// part with the actual decision in it.
fn entry_candidates(content: &str) -> Vec<String> {
    match read_project_entry(content) {
        Some(entry) => vec![entry],
        None => vec!["src/Main.tnx".to_string(), "src/main.tnx".to_string()],
    }
}

/// If `args` has a file, use that. Otherwise read tinox.toml → its
/// `[package] entry` field, falling back to `src/Main.tnx` (then the
/// lowercase `src/main.tnx`) when it isn't declared.
///
/// `Main.tnx` comes first because the compiler itself hard-enforces it:
/// `class Main` must live in a file named `Main.tnx` (one-type-per-file +
/// filename-matches-type-name), and the entry file must define `class Main`
/// (since 2026-08-09). The default used to be `src/main.tnx` alone, naming a
/// file a conformant project is not allowed to have -- so `tinox build` with
/// no argument failed in every project that followed the rules, while
/// `tinox build src/Main.tnx` worked fine (issue #257: 0 projects in this
/// repo had the lowercase file, 4 had `src/Main.tnx` and no `entry`).
///
/// The lowercase name is still accepted as a second candidate rather than
/// simply replaced: a file with no type declaration at all is exempt from
/// the naming rule, so a project really can have a lowercase entry script,
/// and silently ignoring it would trade one broken default for another.
fn resolve_entry_file(args: &[String]) -> Option<String> {
    if let Some(f) = args.iter().enumerate().find(|(i, a)| !a.starts_with('-') && (*i == 0 || !matches!(args[*i - 1].as_str(), "-o" | "--output" | "--error-format" | "--message-format"))).map(|(_, a)| a) {
        return Some(f.clone());
    }
    // Project mode: look for tinox.toml in current dir or parents
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml = dir.join("tinox.toml");
        if toml.exists() {
            let content = build_cache::read_to_string(&toml).ok()?;
            let candidates = entry_candidates(&content);
            for entry in &candidates {
                let candidate = dir.join(entry);
                if candidate.exists() {
                    return Some(candidate.to_string_lossy().into_owned());
                }
            }
            if candidates.len() == 1 {
                eprintln!("error: tinox.toml found but {} is missing", candidates[0]);
            } else {
                eprintln!(
                    "error: tinox.toml found but none of {} exist -- create one, or point `entry` in [package] at your entry file",
                    candidates.join(" or ")
                );
            }
            return None;
        }
        if !dir.pop() { break; }
    }
    eprintln!("error: no input file and no tinox.toml found");
    None
}

/// `--checked`: build the runtime with the heap-kind registry — array/map
/// functions check their pointers and abort loudly on dispatch bugs
/// instead of silently reading garbage. Implemented via TINOX_CFLAGS,
/// which compile_ll_to_exe passes through to both cc invocations.
fn apply_checked_flag(args: &[String]) {
    if args.iter().any(|a| a == "--checked") {
        let mut flags = std::env::var("TINOX_CFLAGS").unwrap_or_default();
        if !flags.contains("-DTINOX_CHECKED") {
            if !flags.is_empty() {
                flags.push(' ');
            }
            flags.push_str("-DTINOX_CHECKED");
            std::env::set_var("TINOX_CFLAGS", flags);
        }
    }
}

fn build(args: &[String]) {
    if let Err(failure) = diagnostics::validate_format(args) { diagnostics::finish(args, Err(failure)); }
    let release = args.iter().any(|a| a == "--release");
    let debug   = args.iter().any(|a| a == "--debug");
    apply_checked_flag(args);
    let opt = if release { OptLevel::Release } else if debug { OptLevel::Debug } else { OptLevel::Release };

    let input_file = match resolve_entry_file(args) {
        Some(f) => f,
        None => {
            if let Some(output) = parse_output_flag(args).or_else(read_project_name) {
                // Entry discovery fails before compile_file acquires its guard.
                // Invalidate a known output under the same per-output lock.
                if let Err(e) = build_cache::Build::begin(&output) { eprintln!("error invalidating build: {e}"); }
            }
            diagnostics::finish(args, Err(Failure::new("driver", None, None, "No entry file found")));
            std::process::exit(1);
        },
    };
    let output_name = parse_output_flag(args).unwrap_or_else(|| {
        read_project_name().unwrap_or_else(|| {
            Path::new(&input_file).file_stem().unwrap_or_default().to_string_lossy().into_owned()
        })
    });

    match compile_file(&input_file, &output_name, opt) {
        Ok(_) => {
            let artifact = Path::new(&output_name).canonicalize().unwrap_or_else(|_| PathBuf::from(&output_name));
            diagnostics::set_artifact(&artifact.to_string_lossy());
            diagnostics::finish_with_message(args, Ok(()), &format!("Compiled successfully: {} ({:?})", output_name, opt))
        }
        Err(e) => diagnostics::finish(args, Err(e)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum OptLevel { Release, Debug }

/// Read `[metrics]` section from the nearest `tinox.toml`, if present.
/// Returns `Some(path)` when `enabled = true` is set; `None` otherwise.
fn read_metrics_config() -> Option<String> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            let mut in_metrics = false;
            let mut enabled = false;
            let mut path = "/metrics".to_string();
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_metrics = line == "[metrics]";
                    continue;
                }
                if !in_metrics { continue; }
                if let Some(rest) = line.strip_prefix("enabled") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    enabled = rest == "true";
                } else if let Some(rest) = line.strip_prefix("path") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("/metrics");
                    path = rest.trim_matches('"').to_string();
                }
            }
            return if enabled { Some(path) } else { None };
        }
        if !dir.pop() { break; }
    }
    None
}

/// Read `[startup] banner` from the nearest `tinox.toml`, if present.
/// Defaults to `true` (the banner is on by default, matching
/// emit_tinox_main_bootstrap's "systemic, no opt-in" design) -- this is
/// purely an escape hatch for programs that have an auto-run endpoint
/// (so the banner would otherwise fire) but still need clean stdout, e.g.
/// a tool piped into another program. Most plain CLI/script-style
/// programs (jgrep-tinox, ygrep-tinox, ...) never trigger the banner in
/// the first place -- it's gated on having at least one @GET/
/// @WebsocketEndpoint/@Amqp*Consumer/@Http3RestController, which those
/// don't have -- so this setting has no effect on them; it's here for
/// the (currently hypothetical, but plausible) case where such a tool
/// gains one later, without anyone having to remember it.
fn read_startup_banner_config() -> bool {
    let mut dir = match std::env::current_dir() {
        Ok(d) => d,
        Err(_) => return true,
    };
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = match build_cache::read_to_string(&toml_path) {
                Ok(c) => c,
                Err(_) => return true,
            };
            let mut in_startup = false;
            let mut banner = true;
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_startup = line == "[startup]";
                    continue;
                }
                if !in_startup { continue; }
                if let Some(rest) = line.strip_prefix("banner") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("true");
                    banner = rest != "false";
                }
            }
            return banner;
        }
        if !dir.pop() { break; }
    }
    true
}

/// `[language] checked_exceptions` in the nearest `tinox.toml` (#524): `"warn"` / `true` report
/// uncaught, undeclared `@Error` classes as warnings, `"error"` fails the build. Returns the
/// project root together with `true` when violations are errors.
fn read_checked_exceptions_config() -> Option<(PathBuf, bool)> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            let mut in_language = false;
            let mut mode = None;
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_language = line == "[language]";
                    continue;
                }
                if !in_language { continue; }
                if let Some(rest) = line.strip_prefix("checked_exceptions") {
                    let value = rest.trim().strip_prefix('=').map(|v| v.trim().trim_matches('"')).unwrap_or("");
                    mode = match value {
                        "warn" | "true" => Some(false),
                        "error" => Some(true),
                        _ => None,
                    };
                }
            }
            return mode.map(|errors| (dir, errors));
        }
        if !dir.pop() { return None; }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AnalysisLevel { Error, Warn, Off }

/// `[analysis]` in the nearest `tinox.toml`: complexity limits (`max_cyclomatic`, `max_nesting`,
/// `max_function_lines`, `max_params`) and `level = "error" | "warn" | "off"`. Without the section
/// (but with a tinox.toml) the defaults apply at level `error`. An unknown key or an unparseable
/// value is a hard error, never a silent fallback. Returns the project root with the settings.
fn read_analysis_config() -> Result<Option<(PathBuf, tinox_typecheck::complexity::Limits, AnalysisLevel)>, Failure> {
    let Ok(mut dir) = std::env::current_dir() else { return Ok(None) };
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let Ok(content) = build_cache::read_to_string(&toml_path) else { return Ok(None) };
            let (limits, level) = parse_analysis_config(&content)
                .map_err(|e| Failure::new("analysis", Some(&toml_path.to_string_lossy()), None, e))?;
            return Ok(Some((dir, limits, level)));
        }
        if !dir.pop() { return Ok(None); }
    }
}

fn parse_analysis_config(content: &str) -> Result<(tinox_typecheck::complexity::Limits, AnalysisLevel), String> {
    let mut limits = tinox_typecheck::complexity::Limits::default();
    let mut level = AnalysisLevel::Error;
    let mut in_analysis = false;
    for line in content.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.starts_with('[') {
            in_analysis = line == "[analysis]";
            continue;
        }
        if !in_analysis || line.is_empty() { continue; }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("[analysis]: cannot parse line '{line}'"));
        };
        let (key, value) = (key.trim(), value.trim().trim_matches('"'));
        let number = |v: &str| v.parse::<u32>().ok().filter(|n| *n > 0)
            .ok_or_else(|| format!("[analysis] {key} must be a positive integer, got '{v}'"));
        match key {
            "max_cyclomatic" => limits.max_cyclomatic = number(value)?,
            "max_nesting" => limits.max_nesting = number(value)?,
            "max_function_lines" => limits.max_function_lines = number(value)?,
            "max_params" => limits.max_params = number(value)?,
            "level" => level = match value {
                "error" => AnalysisLevel::Error,
                "warn" => AnalysisLevel::Warn,
                "off" => AnalysisLevel::Off,
                other => return Err(format!("[analysis] level must be \"error\", \"warn\" or \"off\", got '{other}'")),
            },
            other => return Err(format!(
                "[analysis]: unknown key '{other}' (expected max_cyclomatic, max_nesting, max_function_lines, max_params, level)"
            )),
        }
    }
    Ok((limits, level))
}

/// Enforces the `[analysis]` complexity limits on the project's own sources.
fn check_complexity(ast: &tinox_parser::SourceFile, reported: &mut HashSet<String>) -> Result<(), Failure> {
    let Some((root, limits, level)) = read_analysis_config()? else { return Ok(()) };
    if level == AnalysisLevel::Off { return Ok(()); }
    let root = root.canonicalize().unwrap_or(root);
    let findings = tinox_typecheck::complexity::check(&ast.decls, &limits, &|file: &str| {
        let path = Path::new(file);
        path.starts_with(&root) && !path.components().any(|c| c.as_os_str() == ".tinox")
    });
    if findings.is_empty() { return Ok(()); }
    if level == AnalysisLevel::Warn {
        for f in &findings {
            let warning = format!("{}:{}:{}: {}", f.file, f.span.start.line, f.span.start.column, f.message);
            if reported.insert(warning.clone()) {
                eprintln!("warning: {warning}");
            }
        }
        return Ok(());
    }
    let mut failure = Failure::new("complexity", Some(findings[0].file.as_str()), Some(findings[0].span), findings[0].message.clone());
    for f in findings.iter().skip(1) {
        failure.0[0].related.push(tinox_common::diagnostic::RelatedLocation {
            file: f.file.clone(), range: f.span, message: f.message.clone(),
        });
    }
    Err(failure)
}

/// Runs the `@Throws` checker on the project's own sources when the project enables it.
fn check_declared_exceptions(ast: &tinox_parser::SourceFile) -> Result<(), Failure> {
    let Some((root, as_error)) = read_checked_exceptions_config() else { return Ok(()) };
    let root = root.canonicalize().unwrap_or(root);
    let report = tinox_typecheck::throws::check(&ast.decls, &|file: &str| {
        let path = Path::new(file);
        path.starts_with(&root) && !path.components().any(|c| c.as_os_str() == ".tinox")
    });
    for w in &report.warnings {
        eprintln!("warning: {}:{}:{}: {}", w.file, w.span.start.line, w.span.start.column, w.message);
    }
    if as_error {
        if let Some(first) = report.violations.first() {
            let mut failure = Failure::new("checked-exceptions", Some(first.file.as_str()), Some(first.span), first.message.clone());
            for v in report.violations.iter().skip(1) {
                failure.0[0].related.push(tinox_common::diagnostic::RelatedLocation {
                    file: v.file.clone(), range: v.span, message: v.message.clone(),
                });
            }
            return Err(failure);
        }
    } else {
        for v in &report.violations {
            eprintln!("warning: {}:{}:{}: {}", v.file, v.span.start.line, v.span.start.column, v.message);
        }
    }
    Ok(())
}

struct DbConfig {
    driver: String,
    url: String,
    pool: usize,
    /// `changelog` (path relative to tinox.toml); defaults to migrations/changelog.yaml (issue #410).
    changelog: Option<String>,
    /// Apply the changelog at program start, before `main` runs.
    migrate_on_startup: bool,
    /// Apply the changelog in `tinox test` binaries too (opt-in, issue #425).
    migrate_on_test: bool,
    /// Directory holding the tinox.toml this was read from.
    root: PathBuf,
}

/// Read `[database]` section from the nearest `tinox.toml`, if present.
fn read_database_config() -> Option<DbConfig> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            let mut in_db = false;
            let mut driver = String::new();
            let mut url = String::new();
            // Default pool size when [database] pool is omitted entirely --
            // sized for a small server under real concurrent load, not just
            // "works for a single request at a time" (that's what the old
            // default of 1 amounted to, back when this field was still dead
            // code and every driver shared one single global connection
            // regardless of what it said).
            let mut pool: Option<usize> = None;
            let mut changelog: Option<String> = None;
            let mut migrate_on_startup = false;
            let mut migrate_on_test = false;
            let mut found = false;
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_db = line == "[database]";
                    if in_db { found = true; }
                    continue;
                }
                if !in_db { continue; }
                if let Some(rest) = line.strip_prefix("driver") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    driver = rest.trim_matches('"').to_string();
                } else if let Some(rest) = line.strip_prefix("url") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    url = rest.trim_matches('"').to_string();
                } else if let Some(rest) = line.strip_prefix("changelog") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    changelog = Some(rest.trim_matches('"').to_string());
                } else if let Some(rest) = line.strip_prefix("migrate_on_startup") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    migrate_on_startup = match rest {
                        "true" => true,
                        "false" => false,
                        _ => {
                            eprintln!("error: [database] migrate_on_startup must be true or false, found '{rest}'");
                            std::process::exit(1);
                        }
                    };
                } else if let Some(rest) = line.strip_prefix("migrate_on_test") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    migrate_on_test = match rest {
                        "true" => true,
                        "false" => false,
                        _ => {
                            eprintln!("error: [database] migrate_on_test must be true or false, found '{rest}'");
                            std::process::exit(1);
                        }
                    };
                } else if let Some(rest) = line.strip_prefix("pool") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    match rest.parse::<usize>() {
                        Ok(n) if n >= 1 => pool = Some(n),
                        _ => {
                            eprintln!("error: [database] pool must be a positive integer, found '{rest}'");
                            std::process::exit(1);
                        }
                    }
                }
            }
            if found && !driver.is_empty() {
                return Some(DbConfig { driver, url, pool: pool.unwrap_or(5), changelog, migrate_on_startup, migrate_on_test, root: dir.clone() });
            }
            return None;
        }
        if !dir.pop() { break; }
    }
    None
}

/// Default changelog location, relative to tinox.toml.
const DEFAULT_CHANGELOG: &str = "migrations/changelog.yaml";

/// Absolute path of the project's changelog (`[database] changelog`).
fn changelog_path(cfg: &DbConfig) -> PathBuf {
    cfg.root.join(cfg.changelog.as_deref().unwrap_or(DEFAULT_CHANGELOG))
}

/// Payload-less Tinox enums (name -> variant names) declared in the project's `.tnx` sources, for
/// `enum(Name)` changelog column types. Installed dependencies, `target` and hidden dirs are skipped;
/// files that do not parse are ignored here (the build reports them). An enum with payload variants
/// is registered with no variants so a column referencing it fails with a clear message.
fn project_enums(root: &Path) -> std::collections::BTreeMap<String, Vec<String>> {
    fn walk(dir: &Path, out: &mut std::collections::BTreeMap<String, Vec<String>>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            if path.is_dir() {
                if !name.starts_with('.') && name != "target" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "tnx") {
                let Ok(src) = fs::read_to_string(&path) else { continue };
                let Ok(tokens) = Lexer::new(&src).tokenize() else { continue };
                let Ok(ast) = Parser::new(tokens).parse() else { continue };
                for d in &ast.decls {
                    if let DeclKind::Enum(e) = &d.node {
                        let unit = e.variants.iter().all(|v| v.args.is_empty());
                        let vars = if unit { e.variants.iter().map(|v| v.name.to_string()).collect() } else { vec![] };
                        out.insert(e.name.to_string(), vars);
                    }
                }
            }
        }
    }
    let mut out = std::collections::BTreeMap::new();
    walk(root, &mut out);
    out
}

/// Serialized changelog to embed in the program when it should migrate at startup
/// (`migrate_on_startup = true`, or `TINOX_DB_FORCE_MIGRATE=1` as used by `tinox db update`).
/// A broken changelog is a hard error: a program that cannot migrate must not start.
fn migration_payload(cfg: Option<&DbConfig>) -> Result<Option<String>, String> {
    let Some(cfg) = cfg else { return Ok(None) };
    let forced = env::var("TINOX_DB_FORCE_MIGRATE").map(|v| v == "1").unwrap_or(false);
    if !cfg.migrate_on_startup && !forced {
        return Ok(None);
    }
    let dialect = migrate::Dialect::from_driver(&cfg.driver)?;
    let sets = migrate::load_changelog(&changelog_path(cfg), dialect, &project_enums(&cfg.root))?;
    Ok(Some(migrate::serialize_payload(&sets)))
}

/// Like `migration_payload`, for `tinox test` binaries: only `[database] migrate_on_test = true`
/// (or the forced CLI mode) embeds the changelog; `migrate_on_startup` alone does not.
fn test_migration_payload(cfg: Option<&DbConfig>) -> Result<Option<String>, String> {
    let Some(cfg) = cfg else { return Ok(None) };
    if !cfg.migrate_on_test {
        return Ok(None);
    }
    let dialect = migrate::Dialect::from_driver(&cfg.driver)?;
    let sets = migrate::load_changelog(&changelog_path(cfg), dialect, &project_enums(&cfg.root))?;
    Ok(Some(migrate::serialize_payload(&sets)))
}

/// Read `name` from the nearest `tinox.toml`, if present.
fn read_project_name() -> Option<String> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            for line in content.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("name") {
                    let rest = rest.trim();
                    if let Some(rest) = rest.strip_prefix('=') {
                        let name = rest.trim().trim_matches('"').to_string();
                        if !name.is_empty() {
                            return Some(name);
                        }
                    }
                }
            }
            return None;
        }
        if !dir.pop() { break; }
    }
    None
}

/// Read `version` from the nearest `tinox.toml`, if present. Same
/// deliberately-loose shape as `read_project_name` (first `version =` line
/// in the file, not scoped to `[package]`) -- matches existing convention.
fn read_project_version() -> Option<String> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            for line in content.lines() {
                let line = line.trim();
                if let Some(rest) = line.strip_prefix("version") {
                    let rest = rest.trim();
                    if let Some(rest) = rest.strip_prefix('=') {
                        let version = rest.trim().trim_matches('"').to_string();
                        if !version.is_empty() {
                            return Some(version);
                        }
                    }
                }
            }
            return None;
        }
        if !dir.pop() { break; }
    }
    None
}

/// Container ports the compiled program listens on, plus optional image
/// naming/base overrides -- purely build-time metadata for `tinox docker`.
/// Setting `ports` here doesn't change runtime behavior (the program still
/// binds them itself, e.g. via `HttpServer::new(port)`); it only controls
/// what the generated Dockerfile `EXPOSE`s.
#[derive(Default)]
struct DockerConfig {
    ports: Vec<u16>,
    image: Option<String>,
    base: Option<String>,
    extra_packages: Vec<String>,
    /// Builder image for `--source-build` (default: the pinned
    /// `dockerfile::default_builder_image()` for this compiler version).
    builder: Option<String>,
    /// UID the container process runs as (default `DEFAULT_CONTAINER_UID`;
    /// `0` is an explicit opt-in to running as root).
    uid: Option<u32>,
    /// Extra project-relative paths copied into the `--source-build` context
    /// on top of the allowlist (tinox.toml, tinox.lock, src/, ...).
    include: Vec<String>,
}

/// Parse a TOML-ish inline array (`[8080, 9090]` or `["a", "b"]`) into its
/// raw comma-separated elements, with surrounding whitespace and quotes
/// stripped. Not a general TOML parser -- matches the hand-rolled,
/// single-line-value style the rest of this file's tinox.toml readers use.
fn parse_toml_array(rest: &str) -> Vec<String> {
    let rest = rest.trim();
    let inner = rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or("");
    inner
        .split(',')
        .map(|s| s.trim().trim_matches('"').to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Read the `[docker]` section from the nearest `tinox.toml`, if present.
fn read_docker_config() -> Option<DockerConfig> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            let mut in_docker = false;
            let mut found = false;
            let mut cfg = DockerConfig::default();
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_docker = line == "[docker]";
                    if in_docker { found = true; }
                    continue;
                }
                if !in_docker { continue; }
                if let Some(rest) = line.strip_prefix("ports") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    cfg.ports = parse_toml_array(rest).iter().filter_map(|s| s.parse::<u16>().ok()).collect();
                } else if let Some(rest) = line.strip_prefix("extra_packages") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    cfg.extra_packages = parse_toml_array(rest);
                } else if let Some(rest) = line.strip_prefix("include") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    cfg.include = parse_toml_array(rest);
                } else if let Some(rest) = line.strip_prefix("uid") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    match rest.parse::<u32>() {
                        Ok(u) => cfg.uid = Some(u),
                        Err(_) => {
                            eprintln!("error: [docker] uid must be a non-negative integer, got `{rest}`");
                            std::process::exit(1);
                        }
                    }
                } else if let Some(rest) = line.strip_prefix("builder") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    let v = rest.trim_matches('"').to_string();
                    if !v.is_empty() { cfg.builder = Some(v); }
                } else if let Some(rest) = line.strip_prefix("image") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    let v = rest.trim_matches('"').to_string();
                    if !v.is_empty() { cfg.image = Some(v); }
                } else if let Some(rest) = line.strip_prefix("base") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    let v = rest.trim_matches('"').to_string();
                    if !v.is_empty() { cfg.base = Some(v); }
                }
            }
            return if found { Some(cfg) } else { None };
        }
        if !dir.pop() { break; }
    }
    None
}

/// Whether to compile in the dev-mode introspection API, and on which port.
/// `enabled = true` alone is sufficient -- respected by `tinox build`/`run`
/// too, not gated behind the `tinox dev` command specifically (see
/// `compile_file`'s companion release-build warning for the safety net that
/// decision needs instead).
struct DevConfig {
    enabled: bool,
    port: u16,
    /// Docker image tag for the tinox-devui dashboard `tinox dev` launches
    /// alongside the compiled program. Defaults to `tinox-devui:latest`
    /// (a locally built image, see the tinox-devui repo's README) --
    /// override once a real registry tag exists.
    devui_image: Option<String>,
}

impl Default for DevConfig {
    fn default() -> Self {
        DevConfig { enabled: false, port: 9090, devui_image: None }
    }
}

/// Read the `[dev]` section from the nearest `tinox.toml`, if present.
fn read_dev_config() -> Option<DevConfig> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        let toml_path = dir.join("tinox.toml");
        if toml_path.exists() {
            let content = build_cache::read_to_string(&toml_path).ok()?;
            let mut in_dev = false;
            let mut found = false;
            let mut cfg = DevConfig::default();
            for line in content.lines() {
                let line = line.trim();
                if line.starts_with('[') {
                    in_dev = line == "[dev]";
                    if in_dev { found = true; }
                    continue;
                }
                if !in_dev { continue; }
                if let Some(rest) = line.strip_prefix("enabled") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    cfg.enabled = rest == "true";
                } else if let Some(rest) = line.strip_prefix("port") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    if let Ok(p) = rest.parse::<u16>() {
                        cfg.port = p;
                    }
                } else if let Some(rest) = line.strip_prefix("devui_image") {
                    let rest = rest.trim().strip_prefix('=').map(|s| s.trim()).unwrap_or("");
                    let v = rest.trim_matches('"').to_string();
                    if !v.is_empty() { cfg.devui_image = Some(v); }
                }
            }
            return if found { Some(cfg) } else { None };
        }
        if !dir.pop() { break; }
    }
    None
}

/// Escapes `"` and `\` for embedding a Rust string as a JSON string value.
/// Not a general JSON encoder -- just enough for the handful of
/// tinox.toml-derived string values `build_dev_config_summary_json` embeds.
fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Converts typecheck's per-route parameter bindings (@PathParam/
/// @QueryParam/@PostParam/@HttpContext) into codegen's own duplicated
/// shape -- same explicit-conversion-at-the-boundary convention already
/// used for `DiScope` right below each of this function's two call sites,
/// factored here since the 4-way kind match is more repetitive than
/// DiScope's 3-way one.
fn convert_route_params(
    params: &[tinox_typecheck::annotations::RouteParamBinding],
) -> Vec<tinox_codegen::RouteParamBinding> {
    params.iter().map(|p| tinox_codegen::RouteParamBinding {
        kind: match p.kind {
            tinox_typecheck::annotations::RouteParamKind::PathParam => tinox_codegen::RouteParamKind::PathParam,
            tinox_typecheck::annotations::RouteParamKind::QueryParam => tinox_codegen::RouteParamKind::QueryParam,
            tinox_typecheck::annotations::RouteParamKind::PostParam => tinox_codegen::RouteParamKind::PostParam,
            tinox_typecheck::annotations::RouteParamKind::MultipartParam => tinox_codegen::RouteParamKind::MultipartParam,
            tinox_typecheck::annotations::RouteParamKind::HttpContext => tinox_codegen::RouteParamKind::HttpContext,
        },
        name: p.name.clone(),
        ty: p.ty.clone(),
        log_field: p.log_field.clone(),
    }).collect()
}

/// Walks up from the current directory to find the nearest `tinox.toml`,
/// returning its containing directory -- same search `read_dev_config`/
/// `read_docker_config`/etc. already do, but returning the directory
/// itself instead of a section's parsed contents (needed for the dev-mode
/// introspection API's `/tests/run`, which needs the actual project root
/// to hand to `tinox test`).
fn find_project_root() -> Option<PathBuf> {
    let mut dir = std::env::current_dir().ok()?;
    loop {
        if dir.join("tinox.toml").exists() {
            return Some(dir);
        }
        if !dir.pop() { break; }
    }
    None
}

/// Single-quotes `s` for safe embedding in a `/bin/sh -c` command string
/// (the dev-mode introspection API's `/tests/run` uses `popen`, which
/// invokes a shell), escaping any literal `'` as `'\''`. Only ever applied
/// to compiler-controlled paths (the tinox binary's own path, the project
/// root) -- never request input -- but paths can still contain spaces.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The dev-mode introspection API's `/config` endpoint has two halves: this
/// builds the compile-time one (what's configured in tinox.toml), baked as
/// a JSON constant at codegen time; `tinox_config_dump_json` (runtime.c)
/// builds the other (live `application.properties` values) per request.
/// Deliberately omits `[database] url` even though this endpoint only ever
/// binds to 127.0.0.1 -- connection strings routinely carry credentials,
/// and there's no reason to bake those into the compiled binary's constant
/// pool just to answer "what database am I using".
fn build_dev_config_summary_json() -> String {
    let docker = read_docker_config();
    let db = read_database_config();
    let metrics = read_metrics_config();
    let startup_banner = read_startup_banner_config();

    let docker_json = match docker {
        Some(d) => format!(
            "{{\"enabled\":true,\"ports\":[{}]}}",
            d.ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",")
        ),
        None => "{\"enabled\":false}".to_string(),
    };
    let db_json = match db {
        Some(d) => format!("{{\"enabled\":true,\"driver\":\"{}\"}}", json_escape(&d.driver)),
        None => "{\"enabled\":false}".to_string(),
    };
    let metrics_json = match metrics {
        Some(path) => format!("{{\"enabled\":true,\"path\":\"{}\"}}", json_escape(&path)),
        None => "{\"enabled\":false}".to_string(),
    };

    format!(
        "{{\"docker\":{docker_json},\"database\":{db_json},\"metrics\":{metrics_json},\"startupBanner\":{startup_banner}}}"
    )
}

/// Debian/Ubuntu runtime packages for the shared libraries `compile_ll_to_exe`
/// links against, given the same feature flags that decide what it links.
/// Pure so it's directly unit-testable; `docker_runtime_packages` below
/// gathers the (env-var- and tinox.toml-dependent) inputs.
fn compute_runtime_packages(boehm: bool, tls_enabled: bool, db_driver: Option<&str>, extra: &[String]) -> Vec<String> {
    // libgc1: Boehm GC (-lgc). zlib1g: WebSocket permessage-deflate (-lz).
    // libm/
    // libpthread need no separate package -- part of glibc (libc6).
    let mut pkgs = Vec::new();
    if boehm { pkgs.push("libgc1".to_string()); }
    pkgs.extend(["zlib1g".to_string(), "ca-certificates".to_string()]);
    if tls_enabled {
        pkgs.push("libssl3".to_string());
    }
    match db_driver {
        Some("postgres") => pkgs.push("libpq5".to_string()),
        Some("mysql") => pkgs.push("libmariadb3".to_string()),
        Some("sqlite") => pkgs.push("libsqlite3-0".to_string()),
        _ => {}
    }
    for p in extra {
        if !pkgs.contains(p) {
            pkgs.push(p.clone());
        }
    }
    pkgs
}

/// Reads the same env vars / tinox.toml `[database]` section
/// `compile_ll_to_exe` reads to decide what to link, so the Docker image's
/// installed packages track the actual binary instead of guessing.
fn docker_runtime_packages(boehm: bool, extra: &[String]) -> Vec<String> {
    let tls_enabled = std::env::var("TINOX_TLS").map(|v| v != "0" && v != "false").unwrap_or(true);
    let http3_enabled = tls_enabled
        && std::env::var("TINOX_HTTP3").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false);
    if http3_enabled {
        eprintln!(
            "warning: TINOX_HTTP3 is set, but ngtcp2/nghttp3 runtime package names vary by distro \
             and aren't auto-provisioned here -- add them via [docker] extra_packages in tinox.toml. \
             With --source-build the stock builder image has no ngtcp2/nghttp3 headers, so the build \
             fails (missing ngtcp2/ngtcp2.h) instead of shipping a broken image; use a custom \
             [docker] builder for HTTP/3, or the host build."
        );
    }
    let db_driver = read_database_config();
    compute_runtime_packages(boehm, tls_enabled, db_driver.as_ref().map(|d| d.driver.as_str()), extra)
}

fn parse_flag_value(args: &[String], flag: &str) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == flag {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

/// `--source-build` staging: allowlisted source context + pinned two-stage
/// Dockerfile + `build-info.json` provenance. Returns `(Dockerfile path,
/// build context dir)`. Hard-exits on any failure.
fn stage_source_build(
    cfg: &DockerConfig,
    input_file: &str,
    binary_name: &str,
    base_image: &str,
    packages: &[String],
    uid: u32,
    build_dir: &Path,
) -> (PathBuf, PathBuf) {
    let root = find_project_root().unwrap_or_else(|| {
        eprintln!("error: no tinox.toml found");
        std::process::exit(1);
    });
    let root = root.canonicalize().unwrap_or(root);
    let entry_abs = Path::new(input_file).canonicalize().unwrap_or_else(|_| PathBuf::from(input_file));
    let entry_rel = entry_abs
        .strip_prefix(&root)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| {
            eprintln!("error: entry file {} is outside the project root {}", entry_abs.display(), root.display());
            std::process::exit(1);
        });

    let tls = std::env::var("TINOX_TLS").map(|v| v != "0" && v != "false").unwrap_or(true);
    let http3 = tls && std::env::var("TINOX_HTTP3").map(|v| v == "1" || v.eq_ignore_ascii_case("true")).unwrap_or(false);
    let db_driver = read_database_config().map(|d| d.driver);

    let ctx_dir = build_dir.join("ctx");
    let files = dockerfile::stage_source_context(&root, &ctx_dir.join("project"), &entry_rel, &cfg.include)
        .unwrap_or_else(|e| {
            eprintln!("error: cannot stage build context: {e}");
            std::process::exit(1);
        });
    println!("Build context ({} files):", files.len());
    for f in &files {
        println!("  {f}");
    }

    let toml_text = fs::read_to_string(root.join("tinox.toml")).unwrap_or_default();
    let has_dependencies = toml_text.lines().any(|l| l.trim() == "[[dependencies]]");
    let locked = root.join("tinox.lock").is_file();
    if has_dependencies && !locked {
        eprintln!(
            "warning: tinox.toml declares dependencies but there is no tinox.lock -- the build \
             will resolve them from the registry unpinned (run `tinox install` first and commit tinox.lock)"
        );
    }

    // Pin both images by content digest when the daemon can resolve them;
    // otherwise fall back to the tag and record that honestly.
    let builder_tag = cfg.builder.clone().unwrap_or_else(dockerfile::default_builder_image);
    let builder_digest = resolve_image_digest(&builder_tag);
    let base_digest = resolve_image_digest(base_image);
    for (role, tag, d) in [("builder", &builder_tag, &builder_digest), ("base", &base_image.to_string(), &base_digest)] {
        if d.is_none() {
            eprintln!("warning: could not resolve a registry digest for {role} image {tag}; using the mutable tag");
        }
    }
    let builder_ref = builder_digest.clone().unwrap_or_else(|| builder_tag.clone());
    let base_ref = base_digest.clone().unwrap_or_else(|| base_image.to_string());

    let version = env!("CARGO_PKG_VERSION");
    let images = [
        ("builder", builder_digest.unwrap_or_else(|| format!("unresolved ({builder_tag})"))),
        ("base", base_digest.unwrap_or_else(|| format!("unresolved ({base_image})"))),
    ];
    let info = dockerfile::render_build_info(&dockerfile::BuildInfo {
        compiler_version: version,
        target: "linux/amd64",
        images: &images,
        tls,
        http3,
        db_driver: db_driver.as_deref(),
        locked,
        files: &files,
    });
    let write = |path: PathBuf, content: &str| {
        if let Err(e) = fs::write(&path, content) {
            eprintln!("error: cannot write {}: {}", path.display(), e);
            std::process::exit(1);
        }
    };
    write(ctx_dir.join("build-info.json"), &info);

    let labels = vec![
        ("org.opencontainers.image.title".to_string(), binary_name.to_string()),
        ("tinox.compiler.version".to_string(), version.to_string()),
        ("tinox.builder.image".to_string(), images[0].1.clone()),
        ("tinox.base.image".to_string(), images[1].1.clone()),
    ];
    let dockerfile_text = dockerfile::generate_source_build_dockerfile(&dockerfile::SourceBuildSpec {
        builder: &builder_ref,
        base: &base_ref,
        packages,
        binary_name,
        ports: &cfg.ports,
        uid,
        tls,
        http3,
        has_dependencies,
        boehm: native_collector().unwrap_or(Collector::Boehm).links_boehm(),
        labels: &labels,
    });
    let dockerfile_path = ctx_dir.join("Dockerfile");
    write(dockerfile_path.clone(), &dockerfile_text);
    (dockerfile_path, ctx_dir)
}

/// Pulls `image` (best effort: a locally built builder has no registry copy)
/// and returns its content-digest reference `name@sha256:...`, or `None` if
/// the image isn't available / has no repo digest.
fn resolve_image_digest(image: &str) -> Option<String> {
    let _ = Command::new("docker")
        .args(["pull", "--quiet", image])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    let out = Command::new("docker")
        .args(["image", "inspect", "--format", "{{index .RepoDigests 0}}", image])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let d = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if d.contains("@sha256:") { Some(d) } else { None }
}

/// `tinox docker [--tag name:tag] [--debug]` -- compiles the project (same
/// pipeline as `tinox build`, Release by default) and packages the result
/// into a minimal Docker image: install only the runtime shared libraries
/// actually linked, COPY the binary in, EXPOSE the `[docker] ports` from
/// tinox.toml, run it as the entrypoint.
///
/// The binary is compiled on the host and copied into the image rather
/// than rebuilt inside a container, so it must run under the base image's
/// glibc (older host glibc than the image's is fine; newer generally isn't).
/// Rather than silently shipping a binary that fails at container start,
/// the build ends with an `ldd` check inside the freshly built image and
/// hard-fails with the exact missing library if anything doesn't resolve.
fn docker_build(args: &[String]) {
    let docker_available = Command::new("docker")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !docker_available {
        eprintln!("error: `docker` not found on PATH -- install Docker to use `tinox docker`");
        std::process::exit(1);
    }

    let debug = args.iter().any(|a| a == "--debug");
    let opt = if debug { OptLevel::Debug } else { OptLevel::Release };
    let tag_override = parse_flag_value(args, "--tag");
    let source_build = args.iter().any(|a| a == "--source-build");

    // Project mode only -- the [docker] section this command reads only
    // exists in a tinox.toml, so (unlike `build`/`run`) there's no bare-file
    // mode to fall back to.
    let input_file = match resolve_entry_file(&[]) {
        Some(f) => f,
        None => return,
    };

    let cfg = read_docker_config().unwrap_or_default();
    if cfg.ports.is_empty() {
        eprintln!("note: no [docker] ports configured in tinox.toml -- image will not EXPOSE any ports");
    }

    let project_name = read_project_name().unwrap_or_else(|| "app".to_string());
    let binary_name = project_name.clone();
    // Docker image names must be lowercase; only lowercase the name we
    // derive ourselves -- an explicit `image =`/`--tag` is used verbatim.
    let image_ref = tag_override.unwrap_or_else(|| {
        let image_name = cfg.image.clone().unwrap_or_else(|| project_name.to_lowercase());
        format!("{image_name}:latest")
    });
    // debian:trixie-slim (current Debian stable, glibc 2.41) rather than
    // the older bookworm-slim (glibc 2.36) -- bookworm's glibc proved too
    // old in practice for a host-compiled binary from any reasonably
    // current dev machine (Arch, recent Ubuntu/Fedora, ...), tripping the
    // ldd check below on the very first real-world run. Still fully
    // overridable via `[docker] base`.
    let base_image = cfg.base.clone().unwrap_or_else(|| "debian:trixie-slim".to_string());

    let uid = cfg.uid.unwrap_or(DEFAULT_CONTAINER_UID);
    if uid == 0 {
        eprintln!("warning: [docker] uid = 0 -- the container process will run as root");
    }
    let boehm = native_collector().unwrap_or_else(|err| {
        eprintln!("error: {err}");
        std::process::exit(1);
    }).links_boehm();
    let packages = docker_runtime_packages(boehm, &cfg.extra_packages);
    let build_dir = Path::new(".tinox").join("docker");
    if let Err(e) = fs::create_dir_all(&build_dir) {
        eprintln!("error: cannot create {}: {}", build_dir.display(), e);
        std::process::exit(1);
    }

    let (dockerfile_path, context_dir) = if source_build {
        stage_source_build(&cfg, &input_file, &binary_name, &base_image, &packages, uid, &build_dir)
    } else {
        println!("Compiling {binary_name} ({opt:?})...");
        if let Err(e) = compile_file(&input_file, &binary_name, opt) {
            eprintln!("Compilation failed: {}", e);
            std::process::exit(1);
        }
        let staged_binary = build_dir.join(&binary_name);
        if let Err(e) = fs::copy(&binary_name, &staged_binary) {
            eprintln!("error: cannot stage compiled binary into {}: {}", build_dir.display(), e);
            std::process::exit(1);
        }
        let dockerfile = generate_dockerfile(&base_image, &packages, &binary_name, &cfg.ports, uid);
        let dockerfile_path = build_dir.join("Dockerfile");
        if let Err(e) = fs::write(&dockerfile_path, &dockerfile) {
            eprintln!("error: cannot write {}: {}", dockerfile_path.display(), e);
            std::process::exit(1);
        }
        (dockerfile_path, build_dir.clone())
    };

    println!("Building image {image_ref} from {base_image}...");
    let build_status = Command::new("docker")
        .arg("build")
        .arg("-t").arg(&image_ref)
        .arg("-f").arg(&dockerfile_path)
        .arg(&context_dir)
        .status();
    match build_status {
        Ok(s) if s.success() => {}
        Ok(_) => {
            eprintln!("error: `docker build` failed");
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("error: failed to run docker: {}", e);
            std::process::exit(1);
        }
    }

    print!("Verifying linked libraries resolve inside the image... ");
    use std::io::Write as _;
    std::io::stdout().flush().ok();
    let ldd_out = Command::new("docker")
        .args(["run", "--rm", "--entrypoint", "ldd"])
        .arg(&image_ref)
        .arg(format!("/app/{binary_name}"))
        .output();
    match ldd_out {
        Ok(out) => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            let missing: Vec<String> = stdout.lines().filter(|l| l.contains("not found")).map(|l| l.trim().to_string()).collect();
            if !missing.is_empty() {
                println!("FAILED");
                eprintln!("error: image {image_ref} is missing shared libraries the compiled binary needs:");
                for m in &missing {
                    eprintln!("  {}", m);
                }
                eprintln!(
                    "Add the missing package(s) via [docker] extra_packages in tinox.toml \
                     (base image: {base_image}), then run `tinox docker` again."
                );
                std::process::exit(1);
            }
            println!("ok");
        }
        Err(e) => {
            println!("skipped ({e})");
        }
    }

    // The image must really default to the configured unprivileged user --
    // checked against the built image, not just the Dockerfile text.
    let id_out = Command::new("docker")
        .args(["run", "--rm", "--entrypoint", "id"])
        .arg(&image_ref)
        .arg("-u")
        .output();
    match id_out {
        Ok(out) if out.status.success() => {
            let got = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if got != uid.to_string() {
                eprintln!("error: image {image_ref} runs as uid {got}, expected {uid}");
                std::process::exit(1);
            }
            println!("Container user: uid {got}{}", if uid == 0 { " (root, by explicit [docker] uid = 0)" } else { "" });
        }
        _ => eprintln!("warning: could not verify the image's default user"),
    }

    println!("Built {image_ref}");
    println!("Run it with:");
    if cfg.ports.is_empty() {
        println!("  docker run --rm --init {image_ref}");
    } else {
        let publish_flags: String = cfg.ports.iter().map(|p| format!("-p {p}:{p}")).collect::<Vec<_>>().join(" ");
        println!("  docker run --rm --init {publish_flags} {image_ref}");
    }
}

fn parse_output_flag(args: &[String]) -> Option<String> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "-o" {
            return args.get(i + 1).cloned();
        }
        i += 1;
    }
    None
}

fn repl() {
    use std::io::{self, BufRead, Write};

    println!("  Tinox REPL v{}", env!("CARGO_PKG_VERSION"));
    println!("  Type Tinox expressions or declarations. Empty line = evaluate.");
    println!("  :quit  to exit   :clear  to reset session   :help  for commands");
    println!();

    // Accumulated class/function declarations across REPL turns
    let mut session_decls = String::new();
    // Input accumulator for multi-line blocks
    let mut input_buf = String::new();
    let mut line_no: usize = 0;

    let stdin = io::stdin();
    loop {
        let prompt = if input_buf.is_empty() { ">>> " } else { "... " };
        print!("{}", prompt);
        io::stdout().flush().ok();

        let mut line = String::new();
        match stdin.lock().read_line(&mut line) {
            Ok(0) => break, // EOF
            Ok(_) => {}
            Err(e) => { eprintln!("read error: {}", e); break; }
        }
        let trimmed = line.trim_end_matches('\n').trim_end_matches('\r');

        // REPL commands
        match trimmed {
            ":quit" | ":q" | ":exit" => break,
            ":clear" | ":reset" => {
                session_decls.clear();
                input_buf.clear();
                line_no = 0;
                println!("  Session cleared.");
                continue;
            }
            ":help" => {
                println!("  Commands:");
                println!("    :quit / :q     Exit the REPL");
                println!("    :clear         Reset session (forget all declarations)");
                println!("    :session       Show accumulated declarations");
                println!("    :help          Show this message");
                println!();
                println!("  Tinox REPL tips:");
                println!("    • Enter expressions to evaluate them");
                println!("    • Declare functions and classes; they persist across entries");
                println!("    • Multi-line: keep typing — empty line submits");
                continue;
            }
            ":session" => {
                if session_decls.is_empty() {
                    println!("  (empty session)");
                } else {
                    println!("{}", session_decls);
                }
                continue;
            }
            _ => {}
        }

        input_buf.push_str(trimmed);
        input_buf.push('\n');

        let open_braces = input_buf.chars().filter(|&c| c == '{').count();
        let close_braces = input_buf.chars().filter(|&c| c == '}').count();
        let is_empty_submit = trimmed.is_empty() && !input_buf.trim().is_empty();
        let has_open_brace = open_braces > 0;
        // For block constructs (fn, class, etc.): submit only when braces are fully balanced
        // and at least one closing brace has been seen.
        // For simple expressions (no braces): submit immediately.
        let is_complete = if has_open_brace {
            open_braces == close_braces
        } else {
            // No braces yet: submit only if the line doesn't look like it needs more input
            let first = input_buf.split_whitespace().next().unwrap_or("");
            !matches!(first, "fn" | "class" | "interface" | "enum" | "trait"
                           | "if" | "while" | "for" | "loop"
                           | "let" | "var") // let/var need explicit submit (empty line)
        };

        if !is_empty_submit && !is_complete {
            continue;
        }

        let entry = input_buf.trim().to_string();
        input_buf.clear();

        if entry.is_empty() { continue; }

        line_no += 1;
        repl_eval(&entry, &mut session_decls, line_no);
    }

    println!("Bye!");
}

/// Program text for a statement-block entry: the session declarations plus the entry as the
/// body of a throwaway function. Statements are newline-terminated, so the entry is used as typed.
fn repl_statement_source(session_decls: &str, entry: &str, turn: usize) -> String {
    format!(
        "{}\nfn __repl_{}() -> Int64 {{\n{}\n    return 0\n}}\nfn main() -> Int64 {{\n    __repl_{}()\n    return 0\n}}\n",
        session_decls, turn, entry, turn
    )
}

/// Evaluate one REPL entry: either a declaration (saved to session) or an expression (printed).
fn repl_eval(entry: &str, session_decls: &mut String, turn: usize) {
    // Detect declarations: starts with fn, class, interface, enum, let, var at top level
    let first_token = entry.split_whitespace().next().unwrap_or("");
    // Only top-level structural declarations go into session_decls.
    // let/var are statements (must live inside a function body).
    let is_decl = matches!(first_token,
        "fn" | "class" | "interface" | "enum" | "trait" | "import"
    ) || entry.starts_with('@'); // annotations precede class/fn

    if is_decl {
        // Try to parse and type-check the new declaration
        let combined = format!("{}\n{}", session_decls, entry);
        let tokens = match Lexer::new(&combined).tokenize() {
            Ok(t) => t,
            Err(errs) => {
                for e in &errs { eprintln!("error: {}", e.message); }
                return;
            }
        };
        match tinox_parser::Parser::new(tokens).parse() {
            Ok(_) => {
                session_decls.push_str(entry);
                session_decls.push('\n');
                println!("  defined.");
            }
            Err(bag) => {
                for e in &bag.errors { eprintln!("error: {}", e.message); }
            }
        }
        return;
    }

    // Detect if this is a statement block (multiple lines or let/var/println/...).
    // A `;` is not a statement terminator any more (#445), so it is never added
    // here, and one typed by the user is reported by the parser.
    let lines: Vec<&str> = entry.lines().filter(|l| !l.trim().is_empty()).collect();
    let is_multi_line = lines.len() > 1;
    let starts_with_stmt = matches!(first_token, "let" | "var" | "println" | "print" | "return");

    let is_stmt_block = is_multi_line || starts_with_stmt;

    if is_stmt_block {
        let src = repl_statement_source(session_decls, entry, turn);
        match repl_compile_and_run(&src, turn) {
            Ok(output) => {
                if !output.is_empty() {
                    print!("{}", output);
                    if !output.ends_with('\n') { println!(); }
                }
            }
            Err(msg) => eprintln!("error: {}", msg),
        }
        return;
    }

    // Single expression: try to print the value via println()
    let expr_clean = entry.trim_end_matches(';').trim();
    let src = format!(
        "{}\nfn __repl_{}() -> Int64 {{\n    println({})\n    return 0\n}}\nfn main() -> Int64 {{\n    __repl_{}()\n    return 0\n}}\n",
        session_decls, turn, expr_clean, turn
    );

    let result = repl_compile_and_run(&src, turn);
    match result {
        Ok(output) => {
            if !output.is_empty() {
                print!("{}", output);
                if !output.ends_with('\n') { println!(); }
            }
        }
        Err(msg) => {
            // Fallback: run as a void statement (e.g. method calls that return Nothing)
            let src2 = format!(
                "{}\nfn __repl_{}() -> Int64 {{\n    {}\n    return 0\n}}\nfn main() -> Int64 {{\n    __repl_{}()\n    return 0\n}}\n",
                session_decls, turn, expr_clean, turn
            );
            match repl_compile_and_run(&src2, turn) {
                Ok(output) => {
                    if !output.is_empty() {
                        print!("{}", output);
                        if !output.ends_with('\n') { println!(); }
                    }
                }
                Err(_) => eprintln!("error: {}", msg),
            }
        }
    }
}

#[cfg(test)]
mod repl_semantics_tests {
    /// The REPL writes `/tmp/.tinox_repl_<turn>.*`. Each test runs in its own process and
    /// process ids are often consecutive, so `pid + k` collides; `pid * 4 + k` (k < 4) cannot.
    fn repl_test_turn(k: usize) -> usize {
        std::process::id() as usize * 4 + k
    }

    #[test]
    fn repl_preserves_checked_generic_types_and_numeric_promotions() {
        let source = "fn identity<T>(value: T) -> T { return value } fn main() -> Int64 { const byte: UInt8 = 255\nprintln(identity(byte) + 1)\nprintln(identity(1.5))\nreturn 0 }";
        let output = super::repl_compile_and_run(source, repl_test_turn(0)).unwrap();
        assert_eq!(output.trim(), "0\n1.5");
    }

    #[test]
    fn multi_line_and_var_entries_are_used_as_typed_without_semicolons() {
        let entry = "var x: Int64 = 41\nprintln((x + 1).toString())";
        let source = super::repl_statement_source("", entry, 0);
        assert!(!source.contains(';'), "{source}");
        let output = super::repl_compile_and_run(&source, repl_test_turn(1)).unwrap();
        assert_eq!(output.trim(), "42");
    }

    #[test]
    fn a_typed_semicolon_is_reported_not_silently_accepted() {
        let source = super::repl_statement_source("", "var x: Int64 = 1;\nprintln(x.toString())", 0);
        let err = super::repl_compile_and_run(&source, repl_test_turn(2)).unwrap_err();
        assert!(err.contains("semicolons were removed"), "{err}");
    }
}

fn repl_compile_and_run(src: &str, turn: usize) -> Result<String, String> {
    // Lex + parse + check + lower through the same semantic boundary as builds.
    let tokens = Lexer::new(src).tokenize()
        .map_err(|errs| errs.iter().map(|e| e.message.clone()).collect::<Vec<_>>().join("; "))?;

    let mut ast = tinox_parser::Parser::new(tokens).parse()
        .map_err(|bag| bag.errors.iter().map(|e| e.message.clone()).collect::<Vec<_>>().join("; "))?;

    tinox_parser::assign_node_ids(&mut ast);
    let mut checker = tinox_typecheck::TypeChecker::new();
    checker.check(&ast).map_err(|bag| bag.errors.iter().map(|error| error.message.clone()).collect::<Vec<_>>().join("; "))?;
    let mut cg = CodeGen::new();
    cg.set_expr_value_types(checker.expr_value_types());
    cg.set_semantic_facts(checker.semantic_facts());
    let (interfaces, implementations) = checker.interface_info();
    cg.set_interface_info(interfaces, implementations);
    cg.set_local_gc(native_collector()? == Collector::Tinox);
    cg.gen(&ast).map_err(|e| format!("{:?}", e))?;
    let ir = cg.into_ir();

    // Write to a temp file and compile
    let tmp_base = format!("/tmp/.tinox_repl_{}", turn);
    let ir_path = format!("{}.ll", tmp_base);
    fs::write(&ir_path, &ir)
        .map_err(|e| format!("write IR: {}", e))?;

    // Same toolchain path as `tinox build`, so the REPL links whichever collector the
    // build would (Tinox GC by default) and shares the runtime flags and cache.
    let exe = format!("{}.out", tmp_base);
    if let Err(failure) = compile_ll_to_exe(&ir_path, &exe, OptLevel::Debug) {
        let _ = fs::remove_file(&ir_path);
        return Err(format!("{failure}").lines().take(3).collect::<Vec<_>>().join("; "));
    }

    // Run
    let run_out = Command::new(&exe).output()
        .map_err(|e| format!("run: {}", e))?;

    let _ = fs::remove_file(&ir_path);
    let _ = fs::remove_file(&exe);

    if !run_out.status.success() {
        return Err(format!("exited with {}", run_out.status));
    }

    Ok(String::from_utf8_lossy(&run_out.stdout).to_string())
}

/// Declarative schema changelog commands (issue #410).
/// `new`, `generate`, `validate` and `update-sql` need no database; the others compile a
/// stub program that carries the changelog and run it, so the CLI and `migrate_on_startup`
/// execute the exact same engine (`tinox_migrate_run` in runtime.c).
fn db_command(args: &[String]) {
    let fail = |msg: String| -> ! {
        eprintln!("error: {msg}");
        std::process::exit(1);
    };
    let Some(sub) = args.first().map(String::as_str) else {
        fail("usage: tinox db <new|update|status|baseline|generate|diff|rollback|validate|update-sql|release-lock>".to_string());
    };
    if sub == "new" {
        db_new::run(&args[1..]).unwrap_or_else(|e| fail(e));
        return;
    }
    if !matches!(sub, "update" | "status" | "baseline" | "generate" | "diff" | "rollback" | "validate" | "update-sql" | "release-lock") {
        fail(format!("unknown 'tinox db' command '{sub}' (expected new, update, status, baseline, generate, diff, rollback, validate, update-sql or release-lock)"));
    }
    // `rollback --count N | --tag T`; `validate --rollback` also demands every changeSet be reversible.
    let (mut rb_count, mut rb_tag, mut validate_rollback) = (None::<String>, None::<String>, false);
    let mut contexts = String::new();
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match (sub, a.as_str()) {
            ("rollback", "--count") => rb_count = Some(it.next().cloned().unwrap_or_else(|| fail("--count needs a number".into()))),
            ("rollback", "--tag") => rb_tag = Some(it.next().cloned().unwrap_or_else(|| fail("--tag needs a tag name".into()))),
            ("validate", "--rollback") => validate_rollback = true,
            ("update" | "update-sql" | "status" | "baseline", "--contexts") => {
                let value = it.next().unwrap_or_else(|| fail("--contexts needs a comma-separated list".into()));
                contexts = migrate::parse_contexts(value).unwrap_or_else(|e| fail(e));
            }
            _ => fail(format!("unexpected argument '{a}' for 'tinox db {sub}'")),
        }
    }
    if sub == "rollback" {
        match (&rb_count, &rb_tag) {
            (Some(c), None) if c.parse::<u64>().map_or(true, |n| n == 0) => fail("--count must be a positive number".into()),
            (Some(_), None) | (None, Some(_)) => {}
            _ => fail("usage: tinox db rollback --count N | --tag T (exactly one)".into()),
        }
    }
    let Some(cfg) = read_database_config() else {
        fail("no [database] section with a driver in tinox.toml".to_string());
    };
    let dialect = migrate::Dialect::from_driver(&cfg.driver).unwrap_or_else(|e| fail(e));
    let path = changelog_path(&cfg);
    if sub == "generate" {
        let message = migrate::generate(&cfg.root, &path, dialect).unwrap_or_else(|e| fail(e));
        println!("{message}");
        return;
    }
    let sets = migrate::load_changelog(&path, dialect, &project_enums(&cfg.root)).unwrap_or_else(|e| fail(e));
    match sub {
        "validate" => {
            if validate_rollback {
                let bad: Vec<&String> = sets.iter().filter_map(|c| c.rollback.as_ref().err()).collect();
                if !bad.is_empty() {
                    fail(bad.iter().map(|b| b.to_string()).collect::<Vec<_>>().join("\n"));
                }
            }
            println!("{}: {} changeSet(s) valid for {}", path.display(), sets.len(), dialect.name());
            return;
        }
        "update-sql" => {
            for cs in sets.iter().filter(|cs| migrate::matches_contexts(cs, &contexts)) {
                println!("-- changeSet {} by {} ({})", cs.id, cs.author, cs.file);
                for st in &cs.stmts {
                    println!("{st};");
                }
            }
            return;
        }
        _ => {}
    }
    // Relative sqlite URLs resolve against the project root, as with `tinox run` from there.
    if let Err(e) = env::set_current_dir(&cfg.root) {
        fail(format!("cannot enter {}: {e}", cfg.root.display()));
    }
    let stub_dir = cfg.root.join(format!(".tinox_db_stub_{}", std::process::id()));
    let _ = fs::remove_dir_all(&stub_dir);
    if let Err(e) = fs::create_dir_all(&stub_dir) {
        fail(format!("cannot create {}: {e}", stub_dir.display()));
    }
    let stub = stub_dir.join("Main.tnx");
    if let Err(e) = fs::write(&stub, "class Main\n{\n    fnc main() -> Int32\n    {\n        return 0\n    }\n}\n") {
        let _ = fs::remove_dir_all(&stub_dir);
        fail(format!("cannot write {}: {e}", stub.display()));
    }
    env::set_var("TINOX_DB_FORCE_MIGRATE", "1");
    let stub_str = stub.to_string_lossy().into_owned();
    let result = build_cache::run_output(&stub_str, "Release")
        .map_err(|e| e.to_string())
        .and_then(|out| compile_file(&stub_str, &out.to_string_lossy(), OptLevel::Release).map_err(|e| e.to_string()));
    let _ = fs::remove_dir_all(&stub_dir);
    let exe = result.unwrap_or_else(|e| fail(format!("cannot build the migration runner: {e}")));
    if sub == "diff" {
        let drift = schema_diff::run(&exe).unwrap_or_else(|e| fail(e));
        std::process::exit(i32::from(drift));
    }
    let mut runner = Command::new(exe);
    runner.env("TINOX_MIGRATE_MODE", sub);
    runner.env("TINOX_MIGRATE_CONTEXTS", &contexts);
    if let Some(c) = &rb_count { runner.env("TINOX_MIGRATE_ROLLBACK_COUNT", c); }
    if let Some(t) = &rb_tag { runner.env("TINOX_MIGRATE_ROLLBACK_TAG", t); }
    let status = runner
        .status()
        .unwrap_or_else(|e| fail(format!("cannot run the migration runner: {e}")));
    std::process::exit(status.code().unwrap_or(1));
}

fn run_file(args: &[String]) {
    let input_file = match resolve_entry_file(args) {
        Some(f) => f,
        None => std::process::exit(1),
    };
    let opt = if args.iter().any(|a| a == "--debug") { OptLevel::Debug } else { OptLevel::Release };
    apply_checked_flag(args);
    let output = match build_cache::run_output(&input_file, &format!("{opt:?}")) {
        Ok(path) => path,
        Err(e) => { eprintln!("Compilation failed: {}", e); std::process::exit(1); }
    };
    match compile_file(&input_file, &output.to_string_lossy(), opt) {
        Ok(executable) => {
            // Immutable artifacts preserve each run's binary across concurrent
            // rebuilds of the requested output path.
            let status = Command::new(executable).status().expect("Failed to run executable");
            std::process::exit(status.code().unwrap_or(1));
        }
        Err(e) => {
            eprintln!("Compilation failed: {}", e);
            std::process::exit(1);
        }
    }
}

fn print_dev_banner(watching: &str) {
    eprintln!();
    eprintln!("  ████████╗██╗███╗   ██╗ ██████╗ ██╗  ██╗");
    eprintln!("     ██╔══╝██║████╗  ██║██╔═══██╗╚██╗██╔╝");
    eprintln!("     ██║   ██║██╔██╗ ██║██║   ██║ ╚███╔╝ ");
    eprintln!("     ██║   ██║██║╚██╗██║██║   ██║ ██╔██╗ ");
    eprintln!("     ██║   ██║██║ ╚████║╚██████╔╝██╔╝ ██╗");
    eprintln!("     ╚═╝   ╚═╝╚═╝  ╚═══╝ ╚═════╝ ╚═╝  ╚═╝");
    eprintln!();
    eprintln!("  :: Dev Mode ::  (v{})", env!("CARGO_PKG_VERSION"));
    eprintln!("  Watching : {}", watching);
    eprintln!("  Stop     : Ctrl+C");
    eprintln!("  ─────────────────────────────────────────");
    eprintln!();
}

/// Launches the tinox-devui dashboard as a Docker container alongside a
/// `tinox dev`-run program with `[dev] enabled = true` -- reuses the
/// "shell out to docker" pattern `docker_build` already established.
/// `--network host` (Linux-only, matches this whole toolchain's target)
/// lets the container reach the loopback-only introspection API on the
/// host's 127.0.0.1 directly, no `host.docker.internal` needed. A soft
/// failure by design: if docker isn't installed or the image can't be
/// pulled/found, `tinox dev` still runs the actual program fine, just
/// without the dashboard -- printed as a warning, not a hard error.
fn launch_devui_container(cfg: &DevConfig) -> Option<String> {
    let docker_available = Command::new("docker")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !docker_available {
        eprintln!("[dev] docker not found -- skipping the tinox-devui dashboard");
        return None;
    }

    // Default is the real published image (ghcr.io/subnix-work/tinox-devui,
    // pushed by that repo's own `.github/workflows/publish.yml` on every
    // `vX.Y.Z` tag) -- `docker run` pulls it automatically on a machine
    // that's never built it locally. Override to a local `tinox-devui:latest`
    // (or any other tag) via `[dev] devui_image` in tinox.toml when
    // developing the dashboard itself.
    let image = cfg.devui_image.clone()
        .unwrap_or_else(|| "ghcr.io/subnix-work/tinox-devui:latest".to_string());
    let container_name = format!("tinox-devui-{}", std::process::id());
    let app_url = format!("http://127.0.0.1:{}", cfg.port);

    let status = Command::new("docker")
        .args([
            "run", "-d", "--rm", "--network", "host",
            "--name", &container_name,
            "-e", &format!("TINOX_APP_URL={app_url}"),
            &image,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::inherit())
        .status();

    match status {
        Ok(s) if s.success() => {
            // Fixed -- matches tinox-devui's own application.properties
            // (quarkus.http.port=9091), reached directly via --network host.
            let dashboard_url = "http://localhost:9091";
            println!("[dev] tinox-devui dashboard: {dashboard_url}");
            let _ = Command::new("xdg-open").arg(dashboard_url).spawn()
                .or_else(|_| Command::new("open").arg(dashboard_url).spawn());
            Some(container_name)
        }
        _ => {
            eprintln!(
                "[dev] failed to start the tinox-devui container (image '{image}' missing? \
                 build it from the tinox-devui repo: docker build -t {image} .)"
            );
            None
        }
    }
}

fn stop_devui_container(name: &str) {
    let _ = Command::new("docker")
        .args(["stop", name])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

fn dev_mode(args: &[String]) {
    use notify::{RecursiveMode, Watcher};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};

    let input_file = match resolve_entry_file(args) {
        Some(f) => f,
        None => return,
    };
    let exe_name = format!(".tinox_dev_{}", std::process::id());

    print_dev_banner(&input_file);

    // Arc<Mutex<...>> instead of a plain local, because the Ctrl-C handler
    // below (a separate thread, see ctrlc::set_handler) needs to reach the
    // same child process and devui container name to clean them up --
    // without this, hitting Ctrl-C (the ordinary way to exit `tinox dev`)
    // bypasses every cleanup step after the watch loop entirely: SIGINT's
    // default disposition kills the process immediately, and neither the
    // compiled child (still holding its port) nor a `[dev]`-launched
    // tinox-devui container (not in this process's group, so it's NOT
    // killed by the terminal's own SIGINT delivery the way the child is)
    // would ever get cleaned up otherwise.
    let child: Arc<Mutex<Option<std::process::Child>>> = Arc::new(Mutex::new(None));
    let devui_container: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let compile_and_run = {
        let child = Arc::clone(&child);
        let input_file = input_file.clone();
        let exe_name = exe_name.clone();
        move || {
            {
                let mut guard = child.lock().unwrap();
                if let Some(ref mut c) = *guard {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                *guard = None;
            }

            eprint!("[dev] compiling... ");
            match compile_file(&input_file, &exe_name, OptLevel::Debug) {
                Ok(_) => {
                    eprintln!("ok");
                    match Command::new(format!("./{}", exe_name)).spawn() {
                        Ok(c) => {
                            eprintln!("[dev] started (pid {})", c.id());
                            *child.lock().unwrap() = Some(c);
                        }
                        Err(e) => eprintln!("[dev] launch failed: {}", e),
                    }
                }
                Err(e) => eprintln!("[dev] compile error:\n{}", e),
            }
        }
    };

    compile_and_run();

    // Launched once, outside compile_and_run's rebuild cycle: the
    // dashboard container talks to the introspection API over HTTP, so it
    // doesn't need restarting when the compiled program itself is rebuilt
    // (a fresh curl/reconnect on the devui side sees the new routes fine).
    if let Some(cfg) = read_dev_config().filter(|cfg| cfg.enabled) {
        *devui_container.lock().unwrap() = launch_devui_container(&cfg);
    }

    let cleanup = {
        let child = Arc::clone(&child);
        let devui_container = Arc::clone(&devui_container);
        let exe_name = exe_name.clone();
        move || {
            if let Some(ref mut c) = *child.lock().unwrap() {
                let _ = c.kill();
                let _ = c.wait();
            }
            let _ = fs::remove_file(&exe_name);
            let _ = fs::remove_file(format!("{}.ll", exe_name));
            if let Some(ref name) = *devui_container.lock().unwrap() {
                stop_devui_container(name);
            }
        }
    };

    {
        let cleanup = cleanup.clone();
        let _ = ctrlc::set_handler(move || {
            cleanup();
            std::process::exit(0);
        });
    }

    let (tx, rx) = mpsc::channel();
    let mut watcher = notify::recommended_watcher(move |res| {
        let _ = tx.send(res);
    })
    .expect("Failed to create file watcher");

    let watch_dir = Path::new(&input_file)
        .parent()
        .unwrap_or(Path::new("."));
    watcher
        .watch(watch_dir, RecursiveMode::Recursive)
        .expect("Failed to watch directory");

    loop {
        match rx.recv() {
            Ok(Ok(event)) => {
                let is_tnx = event.paths.iter().any(|p| {
                    p.extension().map(|e| e == "tnx").unwrap_or(false)
                });
                if is_tnx {
                    eprintln!("[dev] change detected — rebuilding...");
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    while rx.try_recv().is_ok() {}
                    compile_and_run();
                }
            }
            Ok(Err(e)) => eprintln!("[dev] watcher error: {}", e),
            Err(_) => break,
        }
    }

    cleanup();
}

fn gen_api_contract(args: &[String]) {
    let Some(input) = resolve_entry_file(args) else { std::process::exit(1); };
    let result = (|| -> Result<String, String> {
        let source = fs::read_to_string(&input).map_err(|e| format!("cannot read {input}: {e}"))?;
        let tokens = Lexer::new(&source).tokenize().map_err(|e| format!("lex error: {e:?}"))?;
        let mut ast = Parser::new(tokens).parse().map_err(|e| format!("parse error: {e}"))?;
        let path = Path::new(&input);
        check_one_type_per_file(&ast.decls, path)?;
        check_no_top_level_fn(&ast.decls, path)?;
        check_namespace_path_matches(&ast.decls, path)?;
        stamp_file_identity(&mut ast.decls, path);
        let base = path.parent().unwrap_or(Path::new("."));
        let mut visited = HashSet::new();
        if let Ok(canonical) = path.canonicalize() { visited.insert(canonical); }
        let (deps, missing) = load_dep_dirs(base)?;
        resolve_imports(&mut ast, base, path, &mut visited, &deps, &missing)?;
        check_explicit_imports(path, &deps, &missing)?;
        synthesize_accessors(&mut ast, &input)?;
        tinox_parser::assign_node_ids(&mut ast);
        tinox_typecheck::TypeChecker::new().check(&ast).map_err(|e| format!("type error:\n{e}"))?;
        let annotations = tinox_typecheck::annotations::process_annotations(&ast);
        contract::generate(&ast.decls, &annotations)
    })();
    match result {
        Ok(document) => print!("{document}"),
        Err(error) => { eprintln!("error: {error}"); std::process::exit(1); }
    }
}

fn check(args: &[String]) {
    if let Err(failure) = diagnostics::validate_format(args) { diagnostics::finish(args, Err(failure)); }
    let input = resolve_entry_file(args).unwrap_or_else(|| {
        diagnostics::finish(args, Err(Failure::new("driver", None, None, "No entry file found")));
        std::process::exit(1);
    });
    let mut project = ProjectCheck::default();
    let check_one = |input: &str, project: &mut ProjectCheck| -> Result<(), Failure> {
        prepare_program_covering(input, project).and_then(|(ast, _)| {
            let ann = tinox_typecheck::annotations::process_annotations(&ast);
            validate_program_annotations(&ast, &ann, input)?;
            check_declared_exceptions(&ast)?;
            check_complexity(&ast, &mut project.complexity_warnings)?;
            for warning in ann.deprecated_warnings.iter().chain(&ann.shared_state_warnings) { eprintln!("warning: {warning}"); }
            Ok(())
        })
    };
    // Issue #475: without a file argument, check every source file of the
    // project, not only the code reachable from the entry point.
    let explicit_file = args.iter().enumerate().any(|(i, a)| {
        !a.starts_with('-') && (i == 0 || !matches!(args[i - 1].as_str(), "-o" | "--output" | "--error-format" | "--message-format"))
    });
    if !explicit_file {
        let files = project_source_files(&input);
        let mut diagnostics_all: Vec<tinox_common::diagnostic::Diagnostic> = Vec::new();
        let mut seen_diagnostics: HashSet<String> = HashSet::new();
        for file in &files {
            // A file merged into an earlier program was type-checked, analysed and
            // import-validated there: re-running the whole pipeline for it is the
            // quadratic cost that made `tinox check` take half an hour on a large
            // project. Only files no earlier entry reaches get their own run.
            let canonical = fs::canonicalize(file).unwrap_or_else(|_| PathBuf::from(file));
            if project.covered.contains(&canonical) {
                continue;
            }
            if let Err(failure) = check_one(file, &mut project) {
                for d in failure.0 {
                    if seen_diagnostics.insert(serde_json::to_string(&d).unwrap_or_default()) {
                        diagnostics_all.push(d);
                    }
                }
            }
        }
        let result = if diagnostics_all.is_empty() { Ok(()) } else { Err(Failure(diagnostics_all)) };
        diagnostics::finish_with_message(args, result, &format!("checked {} source files: no errors", files.len()));
        return;
    }
    diagnostics::finish_with_message(args, check_one(&input, &mut project), &format!("{input}: no errors"));
}

/// The entry file plus every `.tnx` under the project's `src/` and `tests/`
/// directories (the entry file's project = nearest `tinox.toml`).
fn project_source_files(entry: &str) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<String>) {
        let Ok(rd) = fs::read_dir(dir) else { return };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.is_dir() {
                if !name.starts_with('.') && name != "target" {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "tnx") {
                out.push(path.to_string_lossy().into_owned());
            }
        }
    }
    let mut files = vec![entry.to_string()];
    if let Some(root) = pm::find_project_root_from(Path::new(entry)) {
        for sub in ["src", "tests"] {
            walk(&root.join(sub), &mut files);
        }
    }
    let mut seen = HashSet::new();
    files.retain(|f| {
        let canonical = fs::canonicalize(f).unwrap_or_else(|_| PathBuf::from(f));
        seen.insert(canonical)
    });
    files
}

fn print_error(file: &str, lines: &[&str], span: tinox_common::Span, message: &str) {
    let line = span.start.line as usize;
    let col = span.start.column as usize;
    eprintln!("{}:{}:{}: error: {}", file, line, col, message);
    if line > 0 && line <= lines.len() {
        let src_line = lines[line - 1];
        eprintln!("{:>4} | {}", line, src_line);
        let padding = " ".repeat(col.saturating_sub(1));
        eprintln!("     | {}^", padding);
    }
}

fn run_tests(args: &[String]) {
    // `[native.test]` in tinox.toml overrides `[native]` for the test programs (issue #506)
    native::set_test_mode(true);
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

fn run_tests_once(args: &[String]) -> bool {
    let json = test_json_mode(args);
    let list_only = args.iter().any(|a| a == "--list");
    let source_files = match collect_test_files(args) {
        Ok(files) => files,
        Err(e) => {
            if json {
                diagnostics::emit("test-collection-error", serde_json::json!({ "file": null, "message": e }));
                diagnostics::emit("test-run-finished", serde_json::json!({ "total": 0, "passed": 0, "failed": 0, "collection_errors": 1, "success": false }));
            } else {
                eprintln!("error discovering tests: {}", e);
            }
            return false;
        }
    };
    if source_files.is_empty() {
        if json {
            diagnostics::emit("test-collection-error", serde_json::json!({ "file": null, "message": "no test files found" }));
            diagnostics::emit("test-run-finished", serde_json::json!({ "total": 0, "passed": 0, "failed": 0, "collection_errors": 1, "success": false }));
        } else {
            eprintln!("error: no test files found — run from a project directory or pass a file");
        }
        return false;
    }

    let mut total = 0usize;
    let mut passed = 0usize;
    let mut failed = 0usize;
    let mut collection_errors = 0usize;
    let filters: Vec<String> = parse_test_args(args).map(|a| a.filters.iter().map(|f| f.to_string()).collect()).unwrap_or_default();
    let mut matched_filters: std::collections::HashSet<String> = std::collections::HashSet::new();

    for source_path in &source_files {
        let test_entries = match collect_tests(source_path) {
            Ok(t) => t,
            Err(e) => {
                if json {
                    diagnostics::emit("test-collection-error", serde_json::json!({ "file": source_path, "message": e }));
                } else {
                    eprintln!("error processing {}: {}", source_path, e);
                }
                collection_errors += 1;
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

        let describe = |t: &tinox_typecheck::annotations::TestInfo| serde_json::json!({
            "file": source_path, "class": t.class_name, "method": t.method_name,
            "description": t.description, "line": t.line, "column": t.column,
            "case": t.case_index,
        });

        // Discovery mode: report what exists without compiling or running anything.
        if list_only {
            for t in &test_entries {
                total += 1;
                if json {
                    diagnostics::emit("test-discovered", describe(t));
                } else {
                    println!("{}:{}: {} ({}::{})", source_path, t.line, t.description, t.class_name, t.method_name);
                }
            }
            continue;
        }

        if !json {
            println!("Running {} test{} from {}",
                test_entries.len(),
                if test_entries.len() == 1 { "" } else { "s" },
                source_path);
        }

        // Compile once per source file, then execute each method in a fresh
        // process so mutable statics, native globals and startup state stay isolated.
        let exe = format!(".tinox_test_{}_{}", std::process::id(), total + 1);
        let mut compilation = None;
        for (index, t) in test_entries.iter().enumerate() {
            total += 1;
            if json {
                diagnostics::emit("test-started", describe(t));
            }
            let started = std::time::Instant::now();
            let result = compilation.get_or_insert_with(|| compile_test_exe(source_path, &test_entries, &exe));
            if let Err(e) = result {
                if json {
                    let mut ev = describe(t);
                    ev["phase"] = "compile".into();
                    ev["message"] = format!("compile error: {e}").into();
                    ev["duration_ms"] = (started.elapsed().as_millis() as u64).into();
                    diagnostics::emit("test-failed", ev);
                } else {
                    println!("  FAIL  {} — compile error: {}", t.description, e);
                }
                failed += 1;
                continue;
            }
            // JSON mode captures the program's output so stdout stays a pure event stream.
            let outcome = if json {
                Command::new(format!("./{exe}")).args(["--tinox-test-index", &index.to_string()]).stdin(std::process::Stdio::null()).output().map(|o| (o.status, tail_output(&[o.stdout, o.stderr].concat(), 65536)))
            } else {
                Command::new(format!("./{exe}")).args(["--tinox-test-index", &index.to_string()]).status().map(|s| (s, String::new()))
            };
            let ms = started.elapsed().as_millis() as u64;
            match outcome {
                Ok((s, output)) if s.code() == Some(0) => {
                    if json {
                        let mut ev = describe(t);
                        ev["duration_ms"] = ms.into();
                        ev["output"] = output.into();
                        diagnostics::emit("test-passed", ev);
                    } else {
                        println!("  PASS  {}", t.description);
                    }
                    passed += 1;
                }
                Ok((s, output)) => {
                    if json {
                        let mut ev = describe(t);
                        ev["phase"] = "run".into();
                        ev["message"] = format!("exit code {}", s.code().unwrap_or(-1)).into();
                        ev["exit_code"] = s.code().unwrap_or(-1).into();
                        ev["duration_ms"] = ms.into();
                        ev["output"] = output.into();
                        diagnostics::emit("test-failed", ev);
                    } else {
                        println!("  FAIL  {} — exit code {}", t.description, s.code().unwrap_or(-1));
                    }
                    failed += 1;
                }
                Err(e) => {
                    if json {
                        let mut ev = describe(t);
                        ev["phase"] = "run".into();
                        ev["message"] = e.to_string().into();
                        ev["duration_ms"] = ms.into();
                        diagnostics::emit("test-failed", ev);
                    } else {
                        println!("  FAIL  {} — {}", t.description, e);
                    }
                    failed += 1;
                }
            }
        }
        let _ = fs::remove_file(&exe);
        let _ = fs::remove_file(format!("{exe}.ll"));
    }

    for unmatched in filters.iter().filter(|f| !matched_filters.contains(*f)) {
        let message = format!("--filter `{unmatched}` matched no @Test method (expected Class::method)");
        if json {
            diagnostics::emit("test-collection-error", serde_json::json!({ "file": null, "message": message }));
        } else {
            eprintln!("error: {message}");
        }
        collection_errors += 1;
    }

    if json {
        diagnostics::emit("test-run-finished", serde_json::json!({
            "total": total, "passed": passed, "failed": failed, "collection_errors": collection_errors,
            "listed_only": list_only,
            // Lets an IDE refuse a selected run on an older compiler instead of running the whole file.
            "capabilities": ["filter", "fixtures", "cases"],
            "success": collection_errors == 0 && failed == 0 && (list_only || total > 0),
        }));
    } else if list_only {
        println!("{total} test{} found", if total == 1 { "" } else { "s" });
    } else {
        println!();
        println!("{total} test{} — {passed} passed, {failed} failed",
            if total == 1 { "" } else { "s" });

        println!("{collection_errors} collection errors");
        if total == 0 {
            eprintln!("error: no @Test methods found");
        }
    }
    if list_only {
        return collection_errors == 0;
    }
    total > 0 && failed == 0 && collection_errors == 0
}

// ─── tinox doc ────────────────────────────────────────────────────────────────

/// Recursively collects every .tnx file under `dir` — a multi-file module
/// (e.g. tinox-core's `websocket/` with Ws.tnx/WsClient.tnx/WsFrame.tnx/
/// WsServer.tnx as siblings) needs all of them merged into one doc page,
/// not just whichever file happens to sort first.
fn collect_tnx_files_for_docs(dir: &Path, out: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_tnx_files_for_docs(&path, out);
        } else if path.extension().map(|x| x == "tnx").unwrap_or(false) {
            out.push(path.to_string_lossy().into_owned());
        }
    }
}

fn gen_docs(args: &[String]) {
    let open = args.iter().any(|a| a == "--open");
    let out_override: Option<&String> = args.iter()
        .position(|a| a == "--out")
        .and_then(|i| args.get(i + 1));
    // `--deps-base <dir-or-url>`: where dependency documentation lives, as
    // `<base>/<artifactId>/<version-with-dashes>/docs.html` (#586).
    let deps_base: Option<&String> = args.iter()
        .position(|a| a == "--deps-base")
        .and_then(|i| args.get(i + 1));

    // Collect source files from project or explicit arg, and remember the
    // project root along the way — description/dependencies/examples below
    // all read from files relative to it, same as tinox.toml itself.
    let mut project_root: Option<PathBuf> = None;
    let source_files: Vec<String> = if let Some(f) = args.first().filter(|a| !a.starts_with('-')) {
        vec![f.clone()]
    } else {
        let mut files = Vec::new();
        let mut dir = std::env::current_dir().unwrap_or_default();
        loop {
            if dir.join("tinox.toml").exists() {
                let src = dir.join("src");
                if src.is_dir() {
                    collect_tnx_files_for_docs(&src, &mut files);
                }
                project_root = Some(dir);
                break;
            }
            if !dir.pop() { break; }
        }
        files
    };

    if source_files.is_empty() {
        eprintln!("error: no source files found");
        return;
    }

    let project_name = read_project_name().unwrap_or_else(|| "Tinox Project".to_string());
    let mut doc_items: Vec<DocItem> = Vec::new();

    for path in &source_files {
        let src = match build_cache::read_to_string(path) { Ok(s) => s, Err(_) => continue };
        let mut lexer = Lexer::new(&src);
        let tokens = match lexer.tokenize() { Ok(t) => t, Err(_) => continue };
        let mut parser = tinox_parser::Parser::new(tokens);
        let ast = match parser.parse() { Ok(a) => a, Err(_) => continue };

        for decl in &ast.decls {
            collect_doc_items(&decl.node, &mut doc_items);
        }
    }

    // Description + declared dependencies come straight from tinox.toml —
    // real project metadata, not re-derived/guessed. Examples are read from
    // an `examples/*.tnx` directory next to `src/`, one file per example,
    // sorted by filename so an author can order them (01_basic.tnx, ...).
    let (description, dependencies) = match &project_root {
        Some(root) => match pm::read_manifest(root) {
            Ok(m) => (
                m.package.as_ref().map(|p| p.description.clone()).filter(|d| !d.is_empty()),
                m.dependencies,
            ),
            Err(_) => (None, Vec::new()),
        },
        None => (None, Vec::new()),
    };
    let examples: Vec<(String, String)> = project_root.as_ref()
        .map(|root| root.join("examples"))
        .filter(|dir| dir.is_dir())
        .map(|dir| {
            let mut files: Vec<PathBuf> = fs::read_dir(&dir)
                .map(|entries| entries.flatten()
                    .map(|e| e.path())
                    .filter(|p| p.extension().map(|x| x == "tnx").unwrap_or(false))
                    .collect())
                .unwrap_or_default();
            files.sort();
            files.into_iter()
                .filter_map(|p| {
                    let src = build_cache::read_to_string(&p).ok()?;
                    let stem = p.file_stem()?.to_string_lossy().into_owned();
                    Some((humanize_example_name(&stem), src))
                })
                .collect()
        })
        .unwrap_or_default();

    let out_path = match out_override {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from("docs").join("index.html"),
    };
    // A dependency link is only emitted when it resolves: either the user named
    // the documentation base explicitly, or the published-site layout
    // (`../../<artifact>/<version>/docs.html`) really exists next to the output.
    let out_dir = out_path.parent().filter(|p| !p.as_os_str().is_empty()).map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("."));
    let dep_link = |d: &pm::Dependency| -> Option<String> {
        let tail = format!("{}/{}/docs.html", d.artifact_id, version_path_slug(&d.version));
        match deps_base {
            Some(base) => Some(format!("{}/{}", base.trim_end_matches('/'), tail)),
            None => out_dir.join("../..").join(&tail).is_file().then(|| format!("../../{tail}")),
        }
    };
    let html = render_docs_html(&project_name, description.as_deref(), &dependencies, &examples, &doc_items, &dep_link);

    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("error: cannot create {}: {}", parent.display(), e);
            return;
        }
    }
    if let Err(e) = fs::write(&out_path, &html) {
        eprintln!("error: cannot write {}: {}", out_path.display(), e);
        return;
    }

    println!("Documentation written to {}", out_path.display());

    if open {
        let _ = Command::new("xdg-open").arg(&out_path).spawn()
            .or_else(|_| Command::new("open").arg(&out_path).spawn());
    }
}

/// Issue #186: `tinox graph` -- statically analyzes the project (same
/// project-root/`--out` discovery shape as `gen_docs` above) and writes a
/// Mermaid call-graph diagram seeded from every auto-run entry point
/// (`@GET`/etc, `@WebsocketEndpoint`, `@Amqp10Consumer`/`@Amqp091Consumer`,
/// `@Command`). Runs the same parse -> resolve_imports -> typecheck ->
/// process_annotations pipeline `compile_file` uses (needs a real,
/// type-checked AST: `TypeChecker::interface_info()` backs the
/// interface-dispatch fan-out in `callgraph::build_call_graph`) -- the
/// actual graph construction and Mermaid rendering live in
/// `callgraph.rs`, this function only assembles the AST and writes the
/// output file.
fn gen_call_graph(args: &[String]) {
    let out_override: Option<&String> =
        args.iter().position(|a| a == "--out").and_then(|i| args.get(i + 1));

    let input_file = match resolve_entry_file(args) {
        Some(f) => f,
        None => std::process::exit(1),
    };

    let source = match build_cache::read_to_string(&input_file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read {}: {}", input_file, e);
            std::process::exit(1);
        }
    };
    let mut lexer = Lexer::new(&source);
    let tokens = match lexer.tokenize() {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: lex error: {:?}", e);
            std::process::exit(1);
        }
    };
    let mut parser = Parser::new(tokens);
    let mut ast = match parser.parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("error: parse error: {:?}", e);
            std::process::exit(1);
        }
    };
    if let Err(e) = check_one_type_per_file(&ast.decls, Path::new(&input_file)) {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
    if let Err(e) = check_no_top_level_fn(&ast.decls, Path::new(&input_file)) {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
    if let Err(e) = check_namespace_path_matches(&ast.decls, Path::new(&input_file)) {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
    stamp_file_identity(&mut ast.decls, Path::new(&input_file));

    let base_dir = Path::new(&input_file).parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut visited = HashSet::new();
    if let Ok(c) = Path::new(&input_file).canonicalize() {
        visited.insert(c);
    }
    let (dep_dirs, missing_deps) = load_dep_dirs(&base_dir).unwrap_or_else(|e| {
        eprintln!("error: {e}");
        std::process::exit(1);
    });
    if let Err(e) = resolve_imports(&mut ast, &base_dir, Path::new(&input_file), &mut visited, &dep_dirs, &missing_deps) {
        eprintln!("error: import error: {}", e);
        std::process::exit(1);
    }
    if let Err(e) = check_explicit_imports(Path::new(&input_file), &dep_dirs, &missing_deps) {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
    if let Err(e) = synthesize_accessors(&mut ast, &input_file) {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }

    tinox_parser::assign_node_ids(&mut ast);
    let mut typechecker = tinox_typecheck::TypeChecker::new();
    if let Ok(entry) = Path::new(&input_file).canonicalize() {
        let root = pm::find_project_root_from(&entry).or_else(|| entry.parent().map(Path::to_path_buf));
        if let Some(root) = root { typechecker.set_project_root(root); }
    }
    if let Err(e) = typechecker.check(&ast) {
        eprintln!("error: type error:\n{}", e);
        std::process::exit(1);
    }
    let (iface_methods, class_implements) = typechecker.interface_info();

    let ann_result = tinox_typecheck::annotations::process_annotations(&ast);
    let project_root = pm::find_project_root_from(&base_dir).unwrap_or(base_dir);
    let graph = callgraph::build_call_graph(&ast.decls, &ann_result, &iface_methods, &class_implements, &project_root);

    if graph.entry_points.is_empty() {
        eprintln!(
            "warning: no auto-run entry points found (no @GET/@POST/etc, \
             @WebsocketEndpoint, @Amqp10Consumer/@Amqp091Consumer, or @Command) \
             -- writing an empty graph"
        );
    }

    let mermaid = callgraph::render_mermaid(&graph);

    let out_path = match out_override {
        Some(p) => PathBuf::from(p),
        None => PathBuf::from("docs").join("callgraph.mmd"),
    };
    if let Some(parent) = out_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Err(e) = fs::create_dir_all(parent) {
            eprintln!("error: cannot create {}: {}", parent.display(), e);
            std::process::exit(1);
        }
    }
    if let Err(e) = fs::write(&out_path, &mermaid) {
        eprintln!("error: cannot write {}: {}", out_path.display(), e);
        std::process::exit(1);
    }

    println!(
        "Call graph written to {} ({} entry point{}, {} edge{}, {} unresolved call{})",
        out_path.display(),
        graph.entry_points.len(),
        if graph.entry_points.len() == 1 { "" } else { "s" },
        graph.edges.len(),
        if graph.edges.len() == 1 { "" } else { "s" },
        graph.unresolved.len(),
        if graph.unresolved.len() == 1 { "" } else { "s" },
    );
}

// ── Doc data model ────────────────────────────────────────────────────────────

#[derive(serde::Serialize)]
struct DocParam  { name: String, ty: String }
#[derive(serde::Serialize)]
struct DocMethod { name: String, doc: Option<String>, params: Vec<DocParam>, ret: String, annotations: Vec<String>, is_static: bool }
#[derive(serde::Serialize)]
struct DocField  { name: String, ty: String, doc: Option<String>, annotations: Vec<String> }

#[derive(serde::Serialize)]
#[serde(tag = "kind")]
enum DocItem {
    Class {
        name: String,
        /// Generic type parameters (`["T"]` for `class Foo<T>`), rendered
        /// as an HTML-escaped `<T>` suffix next to the class name --
        /// `name` itself stays the plain, anchor/id-safe class name.
        type_params: Vec<String>,
        doc: Option<String>,
        annotations: Vec<String>,
        fields: Vec<DocField>,
        methods: Vec<DocMethod>,
        implements: Vec<String>,
        extends: Option<String>,
    },
    Interface {
        name: String,
        doc: Option<String>,
        methods: Vec<DocMethod>,
    },
    Function {
        name: String,
        doc: Option<String>,
        params: Vec<DocParam>,
        ret: String,
        annotations: Vec<String>,
    },
}

fn collect_doc_items(decl: &tinox_parser::DeclKind, out: &mut Vec<DocItem>) {
    use tinox_parser::DeclKind;
    match decl {
        DeclKind::Class(c) => {
            // Generic classes (type_params non-empty, e.g. `class
            // GridColumn<T>`) used to be silently excluded from generated
            // docs entirely -- the original guard here was `if
            // c.type_params.is_empty()`, with no arm at all for the
            // generic case, so a module's own generic classes just never
            // appeared on its docs page, no error or warning either.
            // Found while publishing tinox.core:ui 1.0.1 (issue #215
            // follow-up): GridColumn<T>/DataGrid<T> compiled and worked
            // fine, but were completely invisible in the generated
            // docs.html. Fixed by documenting generic classes too --
            // `name` stays the plain, anchor/id-safe class name (used
            // verbatim in `id="class-{name}"`), `type_params` is rendered
            // separately, HTML-escaped, as a `<T>` suffix next to it (see
            // render_docs_html) so a raw `<T>` never ends up unescaped in
            // the page, which would otherwise be parsed as a real HTML
            // tag rather than displayed as text.
            let annotations = c.annotations.iter().map(|a| a.name.clone()).collect();
            let fields = c.fields.iter().map(|f| DocField {
                name: f.name.clone(),
                ty: type_str_simple(&f.field_type),
                doc: f.doc.clone(),
                annotations: f.annotations.iter().map(|a| a.name.clone()).collect(),
            }).collect();
            let methods = c.methods.iter().map(method_to_doc).collect();
            out.push(DocItem::Class {
                name: c.name.clone(),
                type_params: c.type_params.clone(),
                doc: c.doc.clone(),
                annotations,
                fields,
                methods,
                implements: c.implements.clone(),
                extends: c.extends.clone(),
            });
        }
        DeclKind::Interface(i) => {
            let methods = i.methods.iter().map(|m| {
                let params = m.params.iter().map(|p| DocParam { name: p.name.clone(), ty: type_str_simple(&p.param_type) }).collect();
                DocMethod {
                    name: m.name.clone(),
                    doc: m.doc.clone(),
                    params,
                    ret: type_str_simple(&m.ret_type),
                    annotations: m.annotations.iter().map(|a| a.name.clone()).collect(),
                    is_static: false,
                }
            }).collect();
            out.push(DocItem::Interface { name: i.name.clone(), doc: i.doc.clone(), methods });
        }
        DeclKind::Function(f) => {
            let params = f.params.iter().map(|p| DocParam { name: p.name.clone(), ty: type_str_simple(&p.param_type) }).collect();
            out.push(DocItem::Function {
                name: f.name.clone(),
                doc: f.doc.clone(),
                params,
                ret: type_str_simple(&f.ret_type),
                annotations: f.annotations.iter().map(|a| a.name.clone()).collect(),
            });
        }
        DeclKind::Namespace(ns) => {
            for inner in &ns.decls { collect_doc_items(&inner.node, out); }
        }
        _ => {}
    }
}

fn method_to_doc(m: &tinox_parser::Method) -> DocMethod {
    let params = m.params.iter().map(|p| DocParam { name: p.name.clone(), ty: type_str_simple(&p.param_type) }).collect();
    DocMethod {
        name: m.name.clone(),
        doc: m.doc.clone(),
        params,
        ret: type_str_simple(&m.ret_type),
        annotations: m.annotations.iter().map(|a| a.name.clone()).collect(),
        is_static: m.static_,
    }
}

fn type_str_simple(ty: &tinox_parser::Type) -> String { tinox_parser::api::type_name(ty) }

fn render_docs_html(
    project_name: &str,
    description: Option<&str>,
    dependencies: &[pm::Dependency],
    examples: &[(String, String)],
    items: &[DocItem],
    dep_link: &dyn Fn(&pm::Dependency) -> Option<String>,
) -> String {
    let mut nav = String::new();
    let mut body = String::new();

    // 1) Description, 2) Dependencies, 3) Examples, 4) the existing
    // class/interface/function reference — in that fixed order, matching
    // "what it is → what it needs → how to use it → full API".
    if let Some(desc) = description {
        nav.push_str("<li class=\"nav-section\">Overview</li><li><a href=\"#overview\">Description</a></li>");
        body.push_str(&format!(
            "<section id=\"overview\" class=\"item\"><p class=\"doc\" style=\"margin-bottom:0\">{}</p></section>",
            html_escape(desc)
        ));
    }

    if !dependencies.is_empty() {
        nav.push_str("<li class=\"nav-section\">Dependencies</li><li><a href=\"#dependencies\">Dependencies</a></li>");
        let rows: String = dependencies.iter().map(|d| {
            // Unavailable documentation is labelled, not linked to a path that does not exist.
            let name = match dep_link(d) {
                Some(href) => format!("<a href=\"{}\"><code>{}</code></a>", html_escape(&href), html_escape(&d.artifact_id)),
                None => format!("<code>{}</code> <span title=\"documentation not available locally; pass --deps-base to link it\">(no local docs)</span>", html_escape(&d.artifact_id)),
            };
            format!(
                "<tr><td class=\"member-name\">{}</td><td class=\"member-type\"><code>{}</code></td><td>{}</td></tr>",
                name, html_escape(&d.version), html_escape(&d.group)
            )
        }).collect();
        body.push_str(&format!(
            "<section id=\"dependencies\" class=\"item\"><table class=\"members\"><tr><th style=\"text-align:left;color:var(--text3);font-size:0.75rem;text-transform:uppercase;padding-bottom:6px\">Module</th><th style=\"text-align:left;color:var(--text3);font-size:0.75rem;text-transform:uppercase;padding-bottom:6px\">Version</th><th style=\"text-align:left;color:var(--text3);font-size:0.75rem;text-transform:uppercase;padding-bottom:6px\">Group</th></tr>{}</table></section>",
            rows
        ));
    }

    if !examples.is_empty() {
        nav.push_str("<li class=\"nav-section\">Examples</li>");
        let mut ex_body = String::new();
        for (title, src) in examples {
            let slug: String = title.chars().map(|c| if c.is_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
            nav.push_str(&format!("<li><a href=\"#ex-{slug}\">{}</a></li>", html_escape(title)));
            ex_body.push_str(&format!(
                "<section id=\"ex-{slug}\" class=\"item\"><h3 style=\"margin-top:0\">{}</h3><pre><code>{}</code></pre></section>",
                html_escape(title), highlight_tinox_source(src)
            ));
        }
        body.push_str(&ex_body);
    }

    let classes: Vec<&DocItem> = items.iter().filter(|i| matches!(i, DocItem::Class {..})).collect();
    let interfaces: Vec<&DocItem> = items.iter().filter(|i| matches!(i, DocItem::Interface {..})).collect();
    let functions: Vec<&DocItem> = items.iter().filter(|i| matches!(i, DocItem::Function {..})).collect();

    if !classes.is_empty() {
        nav.push_str("<li class=\"nav-section\">Classes</li>");
        for item in &classes {
            if let DocItem::Class { name, .. } = item {
                nav.push_str(&format!("<li><a href=\"#class-{name}\">{name}</a></li>"));
            }
        }
    }
    if !interfaces.is_empty() {
        nav.push_str("<li class=\"nav-section\">Interfaces</li>");
        for item in &interfaces {
            if let DocItem::Interface { name, .. } = item {
                nav.push_str(&format!("<li><a href=\"#iface-{name}\">{name}</a></li>"));
            }
        }
    }
    if !functions.is_empty() {
        nav.push_str("<li class=\"nav-section\">Functions</li>");
        for item in &functions {
            if let DocItem::Function { name, .. } = item {
                nav.push_str(&format!("<li><a href=\"#fn-{name}\">{name}</a></li>"));
            }
        }
    }

    for item in items {
        match item {
            DocItem::Class { name, type_params, doc, annotations, fields, methods, implements, extends } => {
                let anns = render_annotations(annotations);
                let type_params_suffix = if type_params.is_empty() {
                    String::new()
                } else {
                    format!("&lt;{}&gt;", html_escape(&type_params.join(", ")))
                };
                let mut subtitle = String::new();
                if let Some(p) = extends { subtitle.push_str(&format!(" extends <code>{p}</code>")); }
                if !implements.is_empty() {
                    subtitle.push_str(&format!(" implements {}", implements.iter().map(|i| format!("<code>{i}</code>")).collect::<Vec<_>>().join(", ")));
                }
                body.push_str(&format!(
                    "<section id=\"class-{name}\" class=\"item\"><h2 class=\"item-name\">{anns}<span class=\"kw\">class</span> {name}{type_params_suffix}{subtitle}</h2>"
                ));
                if let Some(d) = doc { body.push_str(&format!("<p class=\"doc\">{}</p>", html_escape(d))); }

                if !fields.is_empty() {
                    body.push_str("<h3>Fields</h3><table class=\"members\">");
                    for f in fields {
                        let fanns = render_annotations(&f.annotations);
                        let fdoc = f.doc.as_deref().unwrap_or("");
                        body.push_str(&format!(
                            "<tr><td class=\"member-name\">{fanns}<code>{}</code></td><td class=\"member-type\"><code>{}</code></td><td>{}</td></tr>",
                            html_escape(&f.name), html_escape(&f.ty), html_escape(fdoc)
                        ));
                    }
                    body.push_str("</table>");
                }
                if !methods.is_empty() {
                    body.push_str("<h3>Methods</h3>");
                    for m in methods {
                        render_method_html(&mut body, m);
                    }
                }
                body.push_str("</section>");
            }
            DocItem::Interface { name, doc, methods } => {
                body.push_str(&format!(
                    "<section id=\"iface-{name}\" class=\"item\"><h2 class=\"item-name\"><span class=\"kw\">interface</span> {name}</h2>"
                ));
                if let Some(d) = doc { body.push_str(&format!("<p class=\"doc\">{}</p>", html_escape(d))); }
                for m in methods { render_method_html(&mut body, m); }
                body.push_str("</section>");
            }
            DocItem::Function { name, doc, params, ret, annotations } => {
                let anns = render_annotations(annotations);
                let sig = render_sig(name, params, ret, false);
                body.push_str(&format!(
                    "<section id=\"fn-{name}\" class=\"item\"><h2 class=\"item-name\">{anns}<span class=\"kw\">fn</span> {sig}</h2>"
                ));
                if let Some(d) = doc { body.push_str(&format!("<p class=\"doc\">{}</p>", html_escape(d))); }
                body.push_str("</section>");
            }
        }
    }

    // Same palette/layout conventions as docs_en.html (the hand-written
    // language reference) so auto-generated per-module doc pages read as
    // one consistent site rather than a visibly different tool's output.
    format!(r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{project_name} — Tinox Docs</title>
<style>
@import url('https://fonts.googleapis.com/css2?family=Space+Grotesk:wght@500;600;700&family=Inter:wght@400;500;600&family=JetBrains+Mono:wght@400;500&display=swap');
:root {{
  --bg:        #070b14;
  --bg2:       rgba(17, 25, 43, 0.6);
  --bg3:       rgba(34, 211, 238, 0.07);
  --sidebar:   rgba(7, 11, 20, 0.72);
  --border:    rgba(103, 232, 249, 0.16);
  --accent:    #22d3ee;
  --accent2:   #a78bfa;
  --link:      #67e8f9;
  --green:     #34d399;
  --text:      #e2e8f0;
  --text2:     #93a4bd;
  --text3:     #64748b;
  --code-bg:   rgba(5, 7, 13, 0.65);
  --tag-bg:    rgba(34, 211, 238, 0.08);
  color-scheme: dark;
}}
* {{ box-sizing: border-box; margin: 0; padding: 0; }}
body {{
  font-family: 'Inter', ui-sans-serif, system-ui, sans-serif;
  background:
    radial-gradient(60rem 32rem at 12% -10%, rgba(34, 211, 238, 0.14), transparent 60%),
    radial-gradient(50rem 30rem at 110% 10%, rgba(167, 139, 250, 0.12), transparent 55%),
    linear-gradient(180deg, #05070d 0%, #070b14 40%, #060910 100%);
  background-attachment: fixed;
  color: var(--text);
  line-height: 1.7;
  display: flex;
  min-height: 100vh;
}}
body::before {{
  content: '';
  position: fixed;
  inset: 0;
  pointer-events: none;
  z-index: 0;
  background-image:
    linear-gradient(rgba(103, 232, 249, 0.035) 1px, transparent 1px),
    linear-gradient(90deg, rgba(103, 232, 249, 0.035) 1px, transparent 1px);
  background-size: 40px 40px;
  mask-image: radial-gradient(80% 60% at 50% 0%, black, transparent 75%);
}}
nav {{ position: sticky; top: 0; z-index: 1; width: 270px; min-width: 270px; height: 100vh; background: var(--sidebar); border-right: 1px solid var(--border); backdrop-filter: blur(14px); -webkit-backdrop-filter: blur(14px); padding: 32px 0; overflow-y: auto; flex-shrink: 0; }}
nav h1 {{ padding: 0 24px 20px; border-bottom: 1px solid var(--border); margin-bottom: 12px; font-family: 'Space Grotesk', 'JetBrains Mono', sans-serif; font-size: 1.2rem; font-weight: 700; letter-spacing: -0.2px; background: linear-gradient(120deg, #f8fafc 0%, #67e8f9 55%, #a78bfa 100%); -webkit-background-clip: text; background-clip: text; color: transparent; }}
nav ul {{ list-style: none; }}
nav li.nav-section {{ font-size: 0.65rem; font-weight: 700; text-transform: uppercase; letter-spacing: 1.2px; color: var(--text3); padding: 16px 24px 6px; }}
nav li a {{ display: block; padding: 7px 24px; color: var(--text2); text-decoration: none; font-size: 0.88rem; border-left: 2px solid transparent; transition: all 0.15s; }}
nav li a:hover {{ color: var(--text); background: var(--bg3); border-left-color: var(--accent); }}
main {{ position: relative; z-index: 1; flex: 1; min-width: 0; padding: 56px clamp(2rem, 4vw, 4rem); }}
main h1 {{ font-family: 'Space Grotesk', 'Inter', sans-serif; font-size: 1.9rem; font-weight: 700; color: #fff; margin-bottom: 8px; letter-spacing: -0.4px; }}
main > p.generated-by {{ color: var(--text3); margin-bottom: 28px; font-size: 0.78rem; }}
.tool-tag {{ font-family: 'JetBrains Mono', ui-monospace, monospace; color: var(--text3); }}
.item {{ border: 1px solid var(--border); border-radius: 10px; padding: 24px; margin-bottom: 24px; background: var(--bg2); backdrop-filter: blur(12px); -webkit-backdrop-filter: blur(12px); }}
.item-name {{ font-size: 1.1rem; font-weight: 600; color: var(--text); margin-bottom: 12px; font-family: 'JetBrains Mono', 'Fira Code', monospace; }}
.kw {{ color: #c792ea; }}
.doc {{ color: var(--text2); font-size: 0.88rem; margin-bottom: 16px; line-height: 1.6; }}
h3 {{ font-size: 0.8rem; color: var(--text3); text-transform: uppercase; letter-spacing: 0.06em; margin: 20px 0 8px; font-weight: 700; }}
table.members {{ width: 100%; border-collapse: collapse; font-size: 0.85rem; }}
table.members tr {{ border-bottom: 1px solid var(--border); }}
table.members td {{ padding: 8px 10px; vertical-align: top; }}
.member-name {{ font-family: 'JetBrains Mono', 'Fira Code', monospace; color: var(--text); width: 35%; }}
.member-type {{ color: #ffcb6b; width: 20%; }}
.method-sig {{ background: var(--code-bg); border-radius: 6px; padding: 10px 14px; font-family: 'JetBrains Mono', 'Fira Code', monospace; font-size: 0.85rem; color: var(--text); margin-bottom: 8px; border: 1px solid var(--border); }}
.method-doc {{ color: var(--text2); font-size: 0.85rem; margin-bottom: 12px; line-height: 1.5; }}
.ann {{ color: var(--green); font-size: 0.78rem; display: inline-block; margin-right: 6px; }}
code {{ font-family: 'JetBrains Mono', 'Fira Code', monospace; font-size: 0.85em; background: var(--code-bg); border: 1px solid var(--border); border-radius: 4px; padding: 2px 6px; color: var(--link); }}
a {{ color: var(--link); text-decoration: none; }}
a:hover {{ text-decoration: underline; }}
</style>
</head>
<body>
<nav>
  <h1>📦 {project_name}</h1>
  <ul>{nav}</ul>
</nav>
<main>
  <h1>{project_name}</h1>
  <p class="generated-by">Generated by <span class="tool-tag">tinox doc</span></p>
  {body}
</main>
</body>
</html>"#)
}

fn render_method_html(out: &mut String, m: &DocMethod) {
    let anns = render_annotations(&m.annotations);
    let kw = if m.is_static { "fnc" } else { "fn" };
    let sig = render_sig(&m.name, &m.params, &m.ret, m.is_static);
    out.push_str(&format!(
        "<div class=\"method-sig\">{anns}<span class=\"kw\">{kw}</span> {sig}</div>"
    ));
    if let Some(d) = &m.doc {
        out.push_str(&format!("<div class=\"method-doc\">{}</div>", html_escape(d)));
    }
}

fn render_sig(name: &str, params: &[DocParam], ret: &str, _static: bool) -> String {
    let ps: Vec<String> = params.iter()
        .map(|p| format!("{}: <span style=\"color:#ffcb6b\">{}</span>", html_escape(&p.name), html_escape(&p.ty)))
        .collect();
    format!("{}({}) → <span style=\"color:#ffcb6b\">{}</span>", html_escape(name), ps.join(", "), html_escape(ret))
}

fn render_annotations(anns: &[String]) -> String {
    anns.iter().map(|a| format!("<span class=\"ann\">@{a}</span>")).collect()
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `01_basic_publish.tnx` → `Basic publish`; `-`/`_` become spaces, a
/// leading numeric ordering prefix (`01_`, `2-`) is dropped, first letter
/// capitalized. Falls back to the stem itself if that leaves nothing.
/// `1.0.0` → `1-0-0` — the version-directory naming convention used for
/// `docs/tinox-core/<module>/<version>/docs.html` (dots aren't ideal
/// directory-name characters on every filesystem/URL context, dashes are).
fn version_path_slug(version: &str) -> String {
    version.replace('.', "-")
}

fn humanize_example_name(stem: &str) -> String {
    let no_prefix = stem.trim_start_matches(|c: char| c.is_ascii_digit())
        .trim_start_matches(['_', '-']);
    let words: Vec<&str> = if no_prefix.is_empty() { stem } else { no_prefix }
        .split(['_', '-'])
        .filter(|w| !w.is_empty())
        .collect();
    if words.is_empty() {
        return stem.to_string();
    }
    let mut out = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 { out.push(' '); }
        if i == 0 {
            let mut chars = w.chars();
            if let Some(c) = chars.next() {
                out.extend(c.to_uppercase());
                out.push_str(chars.as_str());
            }
        } else {
            out.push_str(w);
        }
    }
    out
}

/// Real-lexer-based syntax highlighting for example code blocks — reuses
/// `tinox_lexer::Lexer` (the same tokenizer the compiler itself runs)
/// rather than a regex approximation, so keywords/strings/comments/numbers
/// are colored exactly per the real grammar, not guessed. Falls back to
/// plain escaped text if the example doesn't lex cleanly. Types aren't a
/// distinct token kind in this lexer, so a capitalized identifier is
/// treated as one — matches this codebase's own PascalCase-for-types,
/// camelCase-for-values convention throughout tinox-core.
fn highlight_tinox_source(src: &str) -> String {
    use tinox_lexer::TokenKind;

    let mut lexer = Lexer::new(src);
    let tokens = match lexer.tokenize() {
        Ok(t) => t,
        Err(_) => return html_escape(src),
    };

    let mut out = String::new();
    let mut pos = 0usize;
    for tok in &tokens {
        let start = tok.span.start.offset as usize;
        let end = tok.span.end.offset as usize;
        if start > pos && start <= src.len() {
            out.push_str(&html_escape(&src[pos..start]));
        }
        if start > end || end > src.len() {
            continue;
        }
        let text = &src[start..end];
        let escaped = html_escape(text);
        let class = match &tok.kind {
            TokenKind::Keyword(_) | TokenKind::Bool(_) => Some("kw"),
            TokenKind::String(_) | TokenKind::RawString(_) | TokenKind::InterpString(_) | TokenKind::Char(_) => Some("str"),
            TokenKind::Integer(_) | TokenKind::BigInteger(_) | TokenKind::Float(_) | TokenKind::IntegerSuffix(_) | TokenKind::FloatSuffix(_) => Some("num"),
            TokenKind::Comment(_) | TokenKind::DocComment(_) => Some("cmt"),
            TokenKind::Ident(name) if name.chars().next().map(|c| c.is_uppercase()).unwrap_or(false) => Some("type"),
            _ => None,
        };
        match class {
            Some(c) => out.push_str(&format!("<span class=\"{}\">{}</span>", c, escaped)),
            None => out.push_str(&escaped),
        }
        pos = end.max(pos);
    }
    if pos < src.len() {
        out.push_str(&html_escape(&src[pos..]));
    }
    out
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

    let base = Path::new(source).parent().unwrap_or(Path::new(".")).to_path_buf();
    let mut visited = HashSet::new();
    if let Ok(c) = Path::new(source).canonicalize() { visited.insert(c); }
    let (dep_dirs, missing_deps) = load_dep_dirs(&base)?;
    resolve_imports(&mut ast, &base, Path::new(source), &mut visited, &dep_dirs, &missing_deps)?;
    check_explicit_imports(Path::new(source), &dep_dirs, &missing_deps)?;
    synthesize_accessors(&mut ast, source)?;
    tinox_parser::assign_node_ids(&mut ast);

    let mut tc = tinox_typecheck::TypeChecker::new();
    tc.check(&ast).map_err(|e| format!("type error:\n{e}"))?;
    let (iface, impls) = tc.interface_info();

    let ann = tinox_typecheck::annotations::process_annotations(&ast);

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
                enum_name: f.enum_name.clone(),
            }).collect(),
        })
        .collect();
    cg.set_entity_entries(entity_entries_test);
    let db_cfg_test = read_database_config();
    cg.set_db_url(db_cfg_test.as_ref().map(|c| c.url.clone()));
    cg.set_db_pool_size(db_cfg_test.as_ref().map(|c| c.pool as i64).unwrap_or(5));
    cg.set_migration_payload(test_migration_payload(db_cfg_test.as_ref()).map_err(|e| format!("changelog: {e}"))?);
    let hooks = tinox_typecheck::annotations::process_annotations(&ast).test_hooks;
    cg.set_test_entries(tests.iter().map(|t| tinox_codegen::TestEntry {
        class: t.class_name.clone(),
        method: t.method_name.clone(),
        args: t.case_args.iter().map(|l| match l {
            tinox_parser::Literal::Integer(v) => tinox_codegen::TestArg::Int(*v),
            tinox_parser::Literal::Float(v) => tinox_codegen::TestArg::Float(*v),
            tinox_parser::Literal::Bool(v) => tinox_codegen::TestArg::Bool(*v),
            tinox_parser::Literal::String(v) => tinox_codegen::TestArg::Str(v.clone()),
            other => unreachable!("@Case literal {other:?} rejected by annotation validation"),
        }).collect(),
        before: hooks.iter().filter(|h| h.class_name == t.class_name && !h.after).map(|h| h.method_name.clone()).collect(),
        after: hooks.iter().filter(|h| h.class_name == t.class_name && h.after).map(|h| h.method_name.clone()).collect(),
    }).collect());
    cg.gen(&ast).map_err(|e| format!("codegen: {e:?}"))?;
    cg.check_undefined_callees()
        .map_err(|e| format!("codegen: {}", e.errors.iter().map(|d| d.message.clone()).collect::<Vec<_>>().join("; ")))?;

    let ir = cg.into_ir();
    let ir_path = format!("{exe}.ll");
    fs::write(&ir_path, ir).map_err(|e| format!("write IR: {e}"))?;
    Ok(compile_ll_to_exe(&ir_path, exe, OptLevel::Debug)?)
}

/// Returns the Tinox standard library directory.
/// Checks TINOX_PATH env var first, then the path relative to this binary's
/// source location (works for `cargo run` during development), then the
/// fixed system install path used by distro packages (e.g. the AUR
/// `tinox-bin` package installs tinox-core to /usr/share/tinox/core).
fn stdlib_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("TINOX_PATH") {
        let pb = PathBuf::from(p);
        if pb.is_dir() {
            return Some(pb);
        }
    }
    // Compiled-in dev path: crates/tinox/../../crates/tinox-core = crates/tinox-core
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/tinox-core");
    if dev.is_dir() {
        return dev.canonicalize().ok();
    }
    let system = PathBuf::from("/usr/share/tinox/core");
    if system.is_dir() {
        return Some(system);
    }
    None
}

/// The always-available "core" tier of `tinox.core.*` — resolves
/// unconditionally via `stdlib_dir()`, exactly like every `tinox.core.*`
/// import did before this split, with no `tinox.toml` declaration needed.
/// Everything else under `tinox.core.*` is "extended tier": it must be
/// declared as a real dependency (group `tinox.core`, the module name as
/// `artifactId`) and installed via `tinox install` — see `resolve_imports`'s
/// branch 3 gating below, and CLAUDE.md's core/extended stdlib split notes.
const CORE_MODULES: &[&str] = &[
    "array", "collections", "set", "queue", "heap", "trie", "graph", "iter",
    "sort", "option", "result", "cache", "pool",
    "math", "mathf", "mathx", "complex", "decimal",
    "string", "fmt", "format", "encoding", "unicode",
    "io", "fs", "env", "process", "debug", "socket",
    "semaphore", "time", "cron", "events",
    "logger", "validation", "regex", "random", "hash", "uuid",
    "base64", "hex", "uri", "bytes",
];

/// Locates runtime.c. Order: `TINOX_RUNTIME_PATH` (the file, or a directory
/// containing it; an invalid value is a hard error, never ignored), the
/// relocatable layout next to the compiler (`<bin>/../share/tinox/runtime.c`),
/// the dev-checkout path baked in at compile time, then the fixed system path.
fn runtime_c_path_result() -> Result<PathBuf, String> {
    if let Some(raw) = std::env::var_os("TINOX_RUNTIME_PATH").filter(|v| !v.is_empty()) {
        let given = PathBuf::from(&raw);
        let file = if given.is_dir() { given.join("runtime.c") } else { given.clone() };
        return if file.is_file() {
            Ok(file)
        } else {
            Err(format!("TINOX_RUNTIME_PATH={} does not point to runtime.c or a directory containing it", given.display()))
        };
    }
    if let Some(prefix) = std::env::current_exe().ok().and_then(|exe| exe.parent().and_then(Path::parent).map(Path::to_path_buf)) {
        let relocatable = prefix.join("share/tinox/runtime.c");
        if relocatable.is_file() {
            return Ok(relocatable);
        }
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../runtime/runtime.c");
    if dev.is_file() {
        return Ok(dev);
    }
    let system = PathBuf::from("/usr/share/tinox/runtime.c");
    if system.is_file() {
        return Ok(system);
    }
    Err("Cannot find runtime.c (set TINOX_RUNTIME_PATH, or install it at <prefix>/share/tinox/runtime.c next to the compiler, or /usr/share/tinox/runtime.c)".to_string())
}

fn runtime_c_path() -> Option<PathBuf> {
    runtime_c_path_result().ok()
}

/// Returns installed dependency directories plus any coordinate-resolved
/// dependency the manifest declares but that isn't installed yet (see
/// `resolve_imports`'s use of the latter to distinguish "never declared"
/// from "declared but `tinox install` wasn't run").
fn load_dep_dirs(base_dir: &Path) -> Result<(Vec<PathBuf>, Vec<pm::MissingDep>), String> {
    match pm::find_project_root_from(base_dir) {
        Some(root) => pm::dependency_dirs(&root, &pm::read_root_manifest(&root)?),
        None => Ok(Default::default()),
    }
}

/// `tinox.core` module names (artifactIds) declared in the nearest
/// tinox.toml's `[[dependencies]]` -- fed into the generated program's
/// startup banner via `CodeGen::set_loaded_modules`. Declared, not
/// actually-imported: simpler and accurate enough (an unused declared
/// dependency is already unusual, not the common case this needs to
/// optimize for), and avoids threading resolved-import bookkeeping across
/// the typecheck/codegen boundary just for a log line.
fn loaded_tinox_core_modules(base_dir: &Path) -> Vec<String> {
    pm::find_project_root_from(base_dir)
        .and_then(|root| pm::read_manifest(&root).ok())
        .map(|m| {
            m.dependencies
                .iter()
                .filter(|d| d.group == "tinox.core")
                .map(|d| d.artifact_id.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// Collects the names of every top-level `class`/`interface`/`enum` in a
/// single file's own decls, descending into `namespace { ... }` wrappers
/// (the stdlib's `namespace tinox.core.X { class Y { ... } }` shape) since
/// those are organizational, not a second nesting level from the user's
/// perspective. Order matches declaration order.
fn collect_type_decl_names(decls: &[tinox_parser::Decl]) -> Vec<&str> {
    let mut names = Vec::new();
    for d in decls {
        match &d.node {
            DeclKind::Class(c) => names.push(c.name.as_str()),
            DeclKind::Interface(i) => names.push(i.name.as_str()),
            DeclKind::Enum(e) => names.push(e.name.as_str()),
            DeclKind::Namespace(ns) => names.extend(collect_type_decl_names(&ns.decls)),
            _ => {}
        }
    }
    names
}

/// Enforces "at most one top-level class/interface/enum per file, and if
/// there is one, the file must be named exactly after it" (case-sensitive).
/// Must run on a SINGLE file's own (pre-merge) decls, before those decls are
/// merged into the importer — once merged, a decl's originating file can no
/// longer be determined (`Spanned<T>` carries no filename). Wired into
/// `resolve_imports` (for every imported file) and `check`/`compile_file`
/// (for the entry file).
fn check_one_type_per_file(decls: &[tinox_parser::Decl], path: &Path) -> Result<(), String> {
    let names = collect_type_decl_names(decls);
    match names.as_slice() {
        [] => Ok(()),
        [only] => {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
            if *only == stem {
                Ok(())
            } else {
                Err(format!(
                    "'{}' declares '{}', but the file must be named '{}.tnx' (one type per file, filename must match exactly)",
                    path.display(),
                    only,
                    only
                ))
            }
        }
        many => Err(format!(
            "'{}' declares {} types ({}), but only one class/interface/enum is allowed per file — split it into separate files",
            path.display(),
            many.len(),
            many.join(", ")
        )),
    }
}

/// Collects `(namespace segments, type name)` for every class/interface/enum
/// declared inside a `namespace a.b.c { ... }` block, at any nesting depth
/// (segments accumulate across nested `namespace` blocks). A type declared
/// OUTSIDE any `namespace` block is intentionally excluded — issue #185's
/// path-mirroring rule is strictly opt-in, matching current adoption
/// exactly (0% of project-local files declare a namespace today; only
/// stdlib-style code does).
fn collect_namespaced_type_decls(decls: &[tinox_parser::Decl]) -> Vec<(Vec<String>, &str)> {
    fn walk<'a>(
        decls: &'a [tinox_parser::Decl],
        prefix: &[String],
        out: &mut Vec<(Vec<String>, &'a str)>,
    ) {
        for d in decls {
            match &d.node {
                DeclKind::Namespace(ns) => {
                    let mut segs = prefix.to_vec();
                    segs.extend(ns.name.iter().cloned());
                    walk(&ns.decls, &segs, out);
                }
                DeclKind::Class(c) if !prefix.is_empty() => {
                    out.push((prefix.to_vec(), c.name.as_str()))
                }
                DeclKind::Interface(i) if !prefix.is_empty() => {
                    out.push((prefix.to_vec(), i.name.as_str()))
                }
                DeclKind::Enum(e) if !prefix.is_empty() => {
                    out.push((prefix.to_vec(), e.name.as_str()))
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(decls, &[], &mut out);
    out
}

/// Issue #185: enforces "a type declared inside `namespace a.b.c { ... }`
/// must live at a file path that mirrors the namespace" — finishes what the
/// one-type-per-file convention started (previously only the LAST namespace
/// segment became a directory, e.g. `crates/tinox-core-ext/amqp10/`, not the
/// full `tinox/core/amqp10/`). Strictly opt-in via
/// `collect_namespaced_type_decls`: a type with no enclosing `namespace`
/// block is exempt, so this only ever fires for stdlib-style code that
/// already declares one.
///
/// Root resolution: walks up from `path`'s parent for the nearest
/// `tinox.toml` (`pm::find_project_root_from`). If found, the mirrored path
/// is checked against whichever of these the file actually resolves under,
/// most specific first: `<manifest_dir>/src` (the ordinary project
/// convention), `<manifest_dir>/tests` (the `tests/<namespace-path>/
/// <TypeName>Test.tnx` convention — a test file's own namespace/type-name
/// pair mirrors the same way a source file's does, just rooted at `tests/`
/// instead of `src/`), else `<manifest_dir>` itself directly (the
/// stdlib-ext convention: `.tnx` files sit directly beside `tinox.toml`, no
/// `src/` layer). If no `tinox.toml` ancestor exists at all, or `path`
/// doesn't resolve under ANY of these, the check is skipped — there's no
/// root to meaningfully validate against.
///
/// Never applied to a file inside an INSTALLED dependency
/// (`.tinox/deps/...` or the global `~/.tinox/repository/...` cache —
/// `pm::dep_install_dir`/`global_dep_install_dir`), detected by a literal
/// `.tinox` path component anywhere in `path`. Hit live during `make
/// check`: a pre-existing core-tier module (`socket`) published before
/// this migration has no `tinox.toml` of its own inside its installed
/// package directory, so `find_project_root_from` walked straight past it
/// and found the CONSUMING project's own manifest instead — producing a
/// nonsensical "must be located at <consumer project root>/tinox/core/
/// socket/Socket.tnx" error for a file the current project doesn't even
/// own. Installed dependencies are pre-vetted, address-scoped, immutable
/// content this check has no business re-validating in the first place
/// (there's nothing a local compile error would let anyone fix); only
/// this project's OWN source is in scope.
/// Every distinct namespace path (as segments) any top-level declaration in
/// `decls` was declared under — issue #194 Phase 2's own notion of "this
/// file's namespace(s)" (at most one in practice, given the one-type-per-
/// file convention, but handled generally). Empty for the common case (no
/// `namespace {}` block at all), which is what keeps Phase 2 a zero-cost
/// no-op for the vast majority of project-local code (see issue #194's own
/// "0% adoption in project-local code" blast-radius finding).
fn own_namespace_paths(decls: &[tinox_parser::Decl]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    for (segs, _name) in collect_namespaced_type_decls(decls) {
        if !out.contains(&segs) {
            out.push(segs);
        }
    }
    out
}

/// Issue #194 Phase 2 ("same namespace as the current file → implicit
/// visibility, no import statement needed"): every `.tnx` file directly in
/// `dir` (no subdirectory recursion — a subdirectory corresponds to a
/// DEEPER namespace segment, a different namespace, per issue #185's
/// namespace-mirroring convention) whose OWN namespace path exactly equals
/// `ns_path`. Checked by actually parsing each candidate, not just trusting
/// directory placement — issue #185's own path-match check is skipped for
/// installed dependencies / when no tinox.toml ancestor exists, so
/// directory placement alone isn't proof. Includes the file this was
/// computed FROM (trivially matches its own namespace) — both call sites
/// rely on their own `visited`/self-equality check to skip it rather than
/// excluding it here, since they already need that check anyway (a
/// same-namespace sibling can itself already be visited via an explicit
/// import, or via ANOTHER sibling's own auto-merge).
fn find_namespace_siblings(dir: &Path, ns_path: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.extension().map(|e| e == "tnx").unwrap_or(false) {
            continue;
        }
        let Ok(source) = build_cache::read_to_string(&p) else { continue };
        let Ok(tokens) = Lexer::new(&source).tokenize() else { continue };
        let Ok(parsed) = Parser::new(tokens).parse() else { continue };
        if own_namespace_paths(&parsed.decls).iter().any(|s| s.as_slice() == ns_path) {
            out.push(p);
        }
    }
    out.sort();
    out
}

fn check_namespace_path_matches(decls: &[tinox_parser::Decl], path: &Path) -> Result<(), String> {
    let namespaced = collect_namespaced_type_decls(decls);
    if namespaced.is_empty() {
        return Ok(());
    }
    let Ok(abs_path) = path.canonicalize() else {
        return Ok(());
    };
    if abs_path.components().any(|c| c.as_os_str() == ".tinox") {
        return Ok(());
    }
    let Some(manifest_dir) = pm::find_project_root_from(path.parent().unwrap_or(Path::new(".")))
    else {
        return Ok(());
    };
    let candidates = [
        manifest_dir.join("src"),
        manifest_dir.join("tests"),
        manifest_dir.clone(),
    ];
    let Some((root, rel)) = candidates.iter().find_map(|candidate| {
        let abs_root = candidate.canonicalize().ok()?;
        let rel = abs_path.strip_prefix(&abs_root).ok()?;
        Some((candidate.clone(), rel.to_path_buf()))
    }) else {
        return Ok(());
    };
    for (segs, type_name) in &namespaced {
        let mut expected = PathBuf::new();
        for seg in segs {
            expected.push(seg);
        }
        expected.push(format!("{}.tnx", type_name));
        if rel != expected {
            return Err(format!(
                "'{}' declares '{}' in namespace '{}', but the file must be located at '{}' to match its namespace",
                path.display(),
                type_name,
                segs.join("."),
                root.join(&expected).display(),
            ));
        }
    }
    Ok(())
}

/// @Getter/@Setter (Lombok-style accessor generation): scans every class in
/// the fully-merged AST (recursing into `namespace { ... }` blocks, since a
/// namespace-wrapped class isn't a direct top-level `Decl`) for a
/// class-level `@Getter`/`@Setter` (applies to every field) or a field-level
/// one (applies to just that field), and splices in a real `get<Field>()`/
/// `set<Field>(value)` `Method` for each field that doesn't already have a
/// hand-written method of that exact name -- Lombok's own "don't override
/// an existing method" behavior.
///
/// Deliberately generates real AST `Method` nodes (via a throwaway mini
/// parse of hand-formatted Tinox source, see `parse_synthetic_method`)
/// instead of following `@JsonSerializable`'s pattern of a hand-registered
/// `FunctionSignature` in the typechecker plus a hardcoded method-name
/// special case in call resolution plus bespoke codegen: that pattern only
/// works because `toJson`/`fromJson` are two fixed, well-known names, not
/// one arbitrary name per field. Once a synthesized accessor is a genuinely
/// ordinary `Method` on the class, the ENTIRE existing method pipeline
/// (typecheck registration, visibility checks, codegen) already handles it
/// with zero extra code -- this pass is the only thing that needs to exist.
/// Must run after `resolve_imports` (so imported classes' own
/// `@Getter`/`@Setter` are covered too) and before `assign_node_ids` (so
/// synthesized methods get real node ids for the typecheck memoization
/// table, same as every hand-written one).
fn synthesize_accessors(ast: &mut tinox_parser::SourceFile, fallback_file: &str) -> Result<(), String> {
    synthesize_accessors_in_decls(&mut ast.decls, fallback_file)?;
    synthesize_enum_helpers(&mut ast.decls)
}

/// Synthesizes `__Enum_<E>` (static `name`, `parse`, `values`) next to every
/// enum whose variants all carry no payload. `name`/`parse` fail hard on a
/// value or text that is not a variant instead of falling back to a default.
/// A variant called `parse`/`values` keeps its meaning as a variant, so the
/// matching helper method is left out. Idempotent: an enum that already has a
/// helper class in the same declaration list is skipped (the merged AST is
/// walked after its imported parts were walked on their own).
fn synthesize_enum_helpers(decls: &mut Vec<tinox_parser::Decl>) -> Result<(), String> {
    fn count_enums(decls: &[tinox_parser::Decl], counts: &mut std::collections::HashMap<String, usize>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Enum(e) => *counts.entry(e.name.clone()).or_default() += 1,
                DeclKind::Namespace(ns) => count_enums(&ns.decls, counts),
                _ => {}
            }
        }
    }
    let mut counts = std::collections::HashMap::new();
    count_enums(decls, &mut counts);
    // Enum names are not module-qualified in the compiler, so two enums with the same name (e.g. the two
    // `MediaType`s of the HTTP modules) would get colliding helpers; those enums get none.
    let ambiguous: HashSet<String> = counts.into_iter().filter(|(_, n)| *n > 1).map(|(name, _)| name).collect();
    synthesize_enum_helpers_in(decls, &ambiguous)
}

fn synthesize_enum_helpers_in(decls: &mut Vec<tinox_parser::Decl>, ambiguous: &HashSet<String>) -> Result<(), String> {
    let existing: HashSet<String> = decls
        .iter()
        .filter_map(|d| if let DeclKind::Class(c) = &d.node { Some(c.name.clone()) } else { None })
        .collect();
    let mut helpers: Vec<(usize, tinox_parser::Decl)> = Vec::new();
    for (index, decl) in decls.iter_mut().enumerate() {
        match &mut decl.node {
            DeclKind::Namespace(ns) => synthesize_enum_helpers_in(&mut ns.decls, ambiguous)?,
            DeclKind::Enum(e) => {
                let helper = format!("{}{}", tinox_parser::ENUM_HELPER_PREFIX, e.name);
                if e.variants.is_empty() || e.variants.iter().any(|v| !v.args.is_empty()) || existing.contains(&helper) || ambiguous.contains(&e.name) {
                    continue;
                }
                let has_variant = |name: &str| e.variants.iter().any(|v| v.name == name);
                let en = &e.name;
                let mut methods = String::new();
                let name_arms: String = e
                    .variants
                    .iter()
                    .map(|v| format!("if (v == {en}::{0}) {{ return \"{0}\" }} ", v.name))
                    .collect();
                methods.push_str(&format!(
                    "fnc name(v: {en}) -> String {{ {name_arms}throw \"{en} has no variant with this value\" }} "
                ));
                if !has_variant("parse") {
                    let parse_arms: String = e
                        .variants
                        .iter()
                        .map(|v| format!("if (s == \"{0}\") {{ return {en}::{0} }} ", v.name))
                        .collect();
                    methods.push_str(&format!(
                        "fnc parse(s: String) -> {en} {{ {parse_arms}throw \"{en} has no variant named '\" + s + \"'\" }} "
                    ));
                }
                if !has_variant("values") {
                    let all: Vec<String> = e.variants.iter().map(|v| format!("{en}::{}", v.name)).collect();
                    methods.push_str(&format!("fnc values() -> List<{en}> {{ return [{}] }} ", all.join(", ")));
                }
                let src = format!("class {helper} {{ {methods}}}");
                let tokens = Lexer::new(&src)
                    .tokenize()
                    .map_err(|err| format!("internal error synthesizing enum helpers: lexer error: {err:?} (generated source: {src})"))?;
                let mut parsed = Parser::new(tokens)
                    .parse()
                    .map_err(|err| format!("internal error synthesizing enum helpers: parse error: {err:?} (generated source: {src})"))?;
                let Some(mut helper_decl) = parsed.decls.pop() else {
                    return Err(format!("internal error synthesizing enum helpers: no declaration produced (generated source: {src})"));
                };
                helper_decl.span = decl.span;
                helpers.push((index, helper_decl));
            }
            _ => {}
        }
    }
    // inserted behind their enum, back to front so the recorded indexes stay valid
    for (index, helper) in helpers.into_iter().rev() {
        decls.insert(index + 1, helper);
    }
    Ok(())
}

fn synthesize_accessors_in_decls(decls: &mut [tinox_parser::Decl], fallback_file: &str) -> Result<(), String> {
    for decl in decls.iter_mut() {
        match &mut decl.node {
            DeclKind::Class(class) => synthesize_accessors_for_class(class, fallback_file)?,
            DeclKind::Namespace(ns) => synthesize_accessors_in_decls(&mut ns.decls, fallback_file)?,
            _ => {}
        }
    }
    Ok(())
}

fn synthesize_accessors_for_class(class: &mut tinox_parser::Class, fallback_file: &str) -> Result<(), String> {
    let class_wants_getter = class.annotations.iter().any(|a| a.name == "Getter");
    let class_wants_setter = class.annotations.iter().any(|a| a.name == "Setter");
    let any_field_annotated = class
        .fields
        .iter()
        .any(|f| f.annotations.iter().any(|a| a.name == "Getter" || a.name == "Setter"));
    if !class_wants_getter && !class_wants_setter && !any_field_annotated {
        return Ok(());
    }

    // Reuse an existing method's file identity for DWARF/error-message
    // attribution when there is one (the common case for anything actually
    // using @Getter/@Setter) -- falls back to the compile unit's own entry
    // file for a pure-data class with no methods at all.
    let file: std::sync::Arc<str> = class
        .methods
        .first()
        .map(|m| m.file.clone())
        .unwrap_or_else(|| std::sync::Arc::from(fallback_file));
    let existing_names: HashSet<String> = class.methods.iter().map(|m| m.name.clone()).collect();
    let formatter = Formatter::new();

    let mut new_methods = Vec::new();
    for field in &class.fields {
        let wants_getter = class_wants_getter || field.annotations.iter().any(|a| a.name == "Getter");
        let wants_setter = class_wants_setter || field.annotations.iter().any(|a| a.name == "Setter");
        if !wants_getter && !wants_setter {
            continue;
        }
        let pascal = pascal_case(&field.name);
        let type_str = formatter.fmt_type(&field.field_type);

        if wants_getter {
            let getter_name = format!("get{pascal}");
            if !existing_names.contains(&getter_name) {
                let src = format!(
                    "class __TinoxAccessorShim {{ fn {getter_name}() -> {type_str} {{ return this.{} }} }}",
                    field.name
                );
                new_methods.push(parse_synthetic_method(&src, &file)?);
            }
        }
        if wants_setter {
            let setter_name = format!("set{pascal}");
            if !existing_names.contains(&setter_name) {
                let src = format!(
                    "class __TinoxAccessorShim {{ fn {setter_name}(value: {type_str}) -> Nothing {{ this.{} = value }} }}",
                    field.name
                );
                new_methods.push(parse_synthetic_method(&src, &file)?);
            }
        }
    }
    class.methods.extend(new_methods);
    Ok(())
}

fn pascal_case(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Lexes+parses `src` (a throwaway `class __TinoxAccessorShim { fn ... }`
/// wrapper -- a bare `fn` can't appear at top level, issue #149) and
/// extracts its one synthesized `Method`, stamping `file` onto it the same
/// way `stamp_file_identity` does for a real, hand-written one.
fn parse_synthetic_method(src: &str, file: &std::sync::Arc<str>) -> Result<tinox_parser::Method, String> {
    let tokens = Lexer::new(src)
        .tokenize()
        .map_err(|e| format!("internal error synthesizing @Getter/@Setter accessor: lexer error: {e:?} (generated source: {src})"))?;
    let mut parsed = Parser::new(tokens)
        .parse()
        .map_err(|e| format!("internal error synthesizing @Getter/@Setter accessor: parse error: {e:?} (generated source: {src})"))?;
    let Some(decl) = parsed.decls.pop() else {
        return Err(format!("internal error synthesizing @Getter/@Setter accessor: no declaration produced (generated source: {src})"));
    };
    let DeclKind::Class(mut shim) = decl.node else {
        return Err(format!("internal error synthesizing @Getter/@Setter accessor: expected a class declaration (generated source: {src})"));
    };
    let Some(mut method) = shim.methods.pop() else {
        return Err(format!("internal error synthesizing @Getter/@Setter accessor: expected a method (generated source: {src})"));
    };
    method.file = file.clone();
    Ok(method)
}

/// Collects the names of every top-level free `fn` WITH A BODY in a single
/// file's own decls (descending into `namespace { ... }` like
/// `collect_type_decl_names` does). `extern fn` declarations are excluded
/// (`StmtKind::Empty` is the parser's marker for a body-less
/// declare-only signature, confirmed in `tinox-codegen`'s `gen_fn`) —
/// those are FFI bindings to `runtime.c`, not free functions in the
/// issue #149 sense, and stay legal.
fn collect_top_level_fn_names(decls: &[tinox_parser::Decl]) -> Vec<&str> {
    let mut names = Vec::new();
    for d in decls {
        match &d.node {
            DeclKind::Function(f) if !matches!(f.body.node, tinox_parser::StmtKind::Empty) => {
                names.push(f.name.as_str())
            }
            DeclKind::Namespace(ns) => names.extend(collect_top_level_fn_names(&ns.decls)),
            _ => {}
        }
    }
    names
}

/// Whether the (post-import-merge) decl list contains a class literally
/// named `Main` — existence only, not full shape validation (that stays
/// `emit_class_main_entry_point`'s job in codegen, which has a real `Span`
/// to attach a precise error to). Used by `compile_file` to hard-error
/// early, with a clearer message than the "undefined reference to
/// tinox_main" link failure that used to be the only signal when no
/// annotation-driven auto-run kind happened to be present either.
fn has_class_named_main(decls: &[tinox_parser::Decl]) -> bool {
    decls.iter().any(|d| match &d.node {
        DeclKind::Class(c) => c.name == "Main",
        DeclKind::Namespace(ns) => has_class_named_main(&ns.decls),
        _ => false,
    })
}

/// Whether `expr` is itself a `DB::raw(...)` call — deliberately mirrors
/// `gen_orm_raw`'s own interception shape in `tinox-codegen/src/codegen.rs`
/// (`obj == Ident("DB") && method == "raw"`) so this compile-time gate and
/// what codegen actually intercepts can never disagree.
fn expr_is_db_raw_call(expr: &tinox_parser::Expr) -> bool {
    matches!(&expr.node, tinox_parser::ExprKind::EnumValue { enum_name, variant, .. }
        if enum_name == "DB" && variant == "raw")
}

/// Finds any `DB::raw(...)` call anywhere in a method body, no matter how
/// deeply nested (inside a lambda, match arm, try/catch, loop, ...).
/// Exhaustive over every `ExprKind`/`StmtKind` variant, mirroring
/// `callgraph.rs`'s `walk_stmt`/`walk_expr` (built for a different purpose —
/// call-graph edges — but the same full-coverage shape), simplified to a
/// plain boolean short-circuit since call-target resolution isn't needed
/// here, only "does a `DB::raw` call exist anywhere in this body".
fn stmt_uses_db_raw(stmt: &tinox_parser::Stmt) -> bool {
    use tinox_parser::StmtKind;
    match &stmt.node {
        StmtKind::Expr(e) => expr_uses_db_raw(e),
        StmtKind::Let { value, .. } | StmtKind::Var { value, .. } => {
            value.as_ref().is_some_and(expr_uses_db_raw)
        }
        StmtKind::Assignment { target, value } => expr_uses_db_raw(target) || expr_uses_db_raw(value),
        StmtKind::If { cond, then_branch, else_branch } => {
            expr_uses_db_raw(cond)
                || stmt_uses_db_raw(then_branch)
                || else_branch.as_deref().is_some_and(stmt_uses_db_raw)
        }
        StmtKind::While { cond, body } => expr_uses_db_raw(cond) || stmt_uses_db_raw(body),
        StmtKind::For { iter, body, .. } => expr_uses_db_raw(iter) || stmt_uses_db_raw(body),
        StmtKind::ForC { init, cond, update, body } => {
            init.as_deref().is_some_and(stmt_uses_db_raw)
                || cond.as_ref().is_some_and(expr_uses_db_raw)
                || update.as_ref().is_some_and(expr_uses_db_raw)
                || stmt_uses_db_raw(body)
        }
        StmtKind::Loop { body } => stmt_uses_db_raw(body),
        StmtKind::Return(e) => e.as_ref().is_some_and(expr_uses_db_raw),
        StmtKind::Throw(e) => expr_uses_db_raw(e),
        StmtKind::Try { body, catches, finally } => {
            stmt_uses_db_raw(body)
                || catches.iter().any(|c| stmt_uses_db_raw(&c.body))
                || finally.as_deref().is_some_and(stmt_uses_db_raw)
        }
        StmtKind::Defer(inner) => stmt_uses_db_raw(inner),
        StmtKind::Block(stmts) => stmts.iter().any(stmt_uses_db_raw),
        StmtKind::Select { arms, default } => {
            arms.iter().any(|a| expr_uses_db_raw(&a.channel) || stmt_uses_db_raw(&a.body))
                || default.as_deref().is_some_and(stmt_uses_db_raw)
        }
        StmtKind::Break | StmtKind::Continue | StmtKind::Empty => false,
    }
}

fn expr_uses_db_raw(expr: &tinox_parser::Expr) -> bool {
    use tinox_parser::ExprKind;
    if expr_is_db_raw_call(expr) {
        return true;
    }
    match &expr.node {
        ExprKind::Literal(_) | ExprKind::Ident(_) | ExprKind::This | ExprKind::Break
        | ExprKind::Continue | ExprKind::Channel => false,
        ExprKind::ArrayLiteral(items) | ExprKind::Tuple(items) => items.iter().any(expr_uses_db_raw),
        ExprKind::MapLiteral(pairs) => pairs.iter().any(|(k, v)| expr_uses_db_raw(k) || expr_uses_db_raw(v)),
        ExprKind::Binary { lhs, rhs, .. } => expr_uses_db_raw(lhs) || expr_uses_db_raw(rhs),
        ExprKind::Unary { operand, .. } => expr_uses_db_raw(operand),
        ExprKind::Call { func, args } => expr_uses_db_raw(func) || args.iter().any(expr_uses_db_raw),
        ExprKind::MethodCall { obj, args, .. } => expr_uses_db_raw(obj) || args.iter().any(expr_uses_db_raw),
        ExprKind::Index { obj, index } => expr_uses_db_raw(obj) || expr_uses_db_raw(index),
        ExprKind::FieldAccess { obj, .. } => expr_uses_db_raw(obj),
        ExprKind::SuperCall { args, .. } => args.iter().any(expr_uses_db_raw),
        ExprKind::New { args, .. } => args.iter().any(expr_uses_db_raw),
        ExprKind::StructLiteral { fields, .. } => fields.iter().any(|(_, v)| expr_uses_db_raw(v)),
        ExprKind::Block(stmts) => stmts.iter().any(stmt_uses_db_raw),
        ExprKind::If { cond, then_branch, else_branch } => {
            expr_uses_db_raw(cond)
                || expr_uses_db_raw(then_branch)
                || else_branch.as_deref().is_some_and(expr_uses_db_raw)
        }
        ExprKind::While { cond, body } => expr_uses_db_raw(cond) || expr_uses_db_raw(body),
        ExprKind::For { iter, body, .. } => expr_uses_db_raw(iter) || expr_uses_db_raw(body),
        ExprKind::Loop { body } => expr_uses_db_raw(body),
        ExprKind::Match { expr: scrutinee, cases } => {
            expr_uses_db_raw(scrutinee)
                || cases.iter().any(|c| c.guard.as_ref().is_some_and(expr_uses_db_raw) || expr_uses_db_raw(&c.body))
        }
        ExprKind::Return(e) => e.as_deref().is_some_and(expr_uses_db_raw),
        ExprKind::Throw(e) => expr_uses_db_raw(e),
        ExprKind::Try { body, catches, finally } => {
            expr_uses_db_raw(body)
                || catches.iter().any(|c| stmt_uses_db_raw(&c.body))
                || finally.as_deref().is_some_and(expr_uses_db_raw)
        }
        ExprKind::Assign { target, value } | ExprKind::CompoundAssign { target, value, .. } => {
            expr_uses_db_raw(target) || expr_uses_db_raw(value)
        }
        ExprKind::Lambda { body, .. } => expr_uses_db_raw(body),
        ExprKind::Spawn(e) | ExprKind::Await(e) | ExprKind::Recv(e) => expr_uses_db_raw(e),
        ExprKind::Send { channel, value } => expr_uses_db_raw(channel) || expr_uses_db_raw(value),
        ExprKind::Cast { expr: inner, .. } | ExprKind::Is { expr: inner, .. } => expr_uses_db_raw(inner),
        ExprKind::Range { start, end, .. } => expr_uses_db_raw(start) || expr_uses_db_raw(end),
        ExprKind::TupleIndex { tuple, .. } => expr_uses_db_raw(tuple),
        ExprKind::EnumValue { args, .. } => args.iter().any(expr_uses_db_raw),
    }
}

/// First `(class, method)` anywhere in the program with a `DB::raw(...)` call
/// in its body, if any — used only for the postgres-only compile-time gate
/// below, mirroring how `has_class_named_main` walks `Class`/`Namespace`
/// decls.
fn find_db_raw_usage(decls: &[tinox_parser::Decl]) -> Option<(String, String)> {
    for d in decls {
        match &d.node {
            DeclKind::Class(c) => {
                for m in &c.methods {
                    if stmt_uses_db_raw(&m.body) {
                        return Some((c.name.clone(), m.name.clone()));
                    }
                }
            }
            DeclKind::Namespace(ns) => {
                if let Some(found) = find_db_raw_usage(&ns.decls) {
                    return Some(found);
                }
            }
            _ => {}
        }
    }
    None
}

/// Issue #149 stage 3: hard-enforces "no top-level `fn` with a body" — the
/// language has no implicit global function namespace anymore, every
/// function must be a class method (`fn`/`fnc`). Mirrors
/// `check_one_type_per_file` exactly: must run on a SINGLE file's own
/// (pre-merge) decls for the same reason (a decl's originating file can't
/// be recovered after `resolve_imports` merges everything), and is wired
/// into the identical call sites (`resolve_imports` for every imported
/// file, `check`/`compile_file`/test-mode entry points for the entry
/// file).
fn check_no_top_level_fn(decls: &[tinox_parser::Decl], path: &Path) -> Result<(), String> {
    let names = collect_top_level_fn_names(decls);
    if names.is_empty() {
        return Ok(());
    }
    Err(format!(
        "'{}' declares {} top-level function{} ({}) — Tinox no longer allows free functions outside a class; move {} into a class as a `fnc` (static) or `fn` (instance) method",
        path.display(),
        names.len(),
        if names.len() == 1 { "" } else { "s" },
        names.join(", "),
        if names.len() == 1 { "it" } else { "them" }
    ))
}

/// Stamps every `Function`/`Class` method's `file` field with `path`
/// (issue #114): the parser has no notion of a filename (`Parser::new`
/// only sees a token stream), so it always leaves `file` at
/// `tinox_parser::UNKNOWN_FILE`. This is the one place — called right
/// after each individual file is parsed, both for the entry file
/// (`compile_file`) and every imported file (`resolve_imports`), BEFORE
/// `resolve_imports` merges everything into one flat decl list — where
/// the real path is actually known. Recurses into `Namespace` decls
/// (matches `CodeGen::gen`'s own decl-walking for `gen_fn`/
/// `gen_class_method`, the only two codegen sites that read `file`).
/// Uses the canonicalized absolute path so DWARF's `!DIFile` directory/
/// filename split (`tinox-codegen`) is well-defined regardless of the
/// cwd `tinox build` was invoked from.
fn stamp_file_identity(decls: &mut [tinox_parser::Decl], path: &Path) {
    let file: std::sync::Arc<str> = std::sync::Arc::from(
        path.canonicalize()
            .unwrap_or_else(|_| path.to_path_buf())
            .to_string_lossy()
            .into_owned(),
    );
    stamp_file_identity_with(decls, &file);
}

fn stamp_file_identity_with(decls: &mut [tinox_parser::Decl], file: &std::sync::Arc<str>) {
    for decl in decls {
        decl.file = Some(file.clone());
        match &mut decl.node {
            DeclKind::Function(f) => f.file = file.clone(),
            DeclKind::Class(c) => {
                for m in &mut c.methods {
                    m.file = file.clone();
                }
            }
            DeclKind::Namespace(ns) => stamp_file_identity_with(&mut ns.decls, file),
            _ => {}
        }
    }
}

/// Resolves a module reference to a list of source files: prefers a single
/// `<name>.tnx` file (legacy / not-yet-migrated modules); if that doesn't
/// exist, falls back to a `<name>/` directory containing one `.tnx` file per
/// top-level type (one-type-per-file convention, Issue: filename must match
/// its type). Returns `Ok(None)` if neither a matching file nor directory
/// exists under `base`; `Err` if the directory exists but is empty/unreadable.
fn resolve_module_paths(
    base: &Path,
    rel_file: &Path,
    rel_dir: &Path,
) -> Result<Option<Vec<PathBuf>>, String> {
    if let Ok(p) = base.join(rel_file).canonicalize() {
        return Ok(Some(vec![p]));
    }
    let dir = base.join(rel_dir);
    if dir.is_dir() {
        let mut files: Vec<PathBuf> = fs::read_dir(&dir)
            .map_err(|e| format!("Cannot read module directory '{}': {}", dir.display(), e))?
            .filter_map(|entry| entry.ok().map(|e| e.path()))
            .filter(|p| p.extension().map(|e| e == "tnx").unwrap_or(false))
            .collect();
        if files.is_empty() {
            return Err(format!("Module directory '{}' contains no .tnx files", dir.display()));
        }
        files.sort();
        let canon: Result<Vec<PathBuf>, String> = files
            .iter()
            .map(|p| p.canonicalize().map_err(|e| format!("Cannot resolve '{}': {}", p.display(), e)))
            .collect();
        return canon.map(Some);
    }
    Ok(None)
}

/// Best-effort `group:artifactId:version` label for an installed
/// dependency directory (`.tinox/deps/<group>/<artifactId>/<version>/`,
/// see `pm::dep_install_dir`), for the ambiguous-import diagnostic below.
/// Falls back to the raw path if it doesn't have that shape (defensive
/// only — every entry `installed_dep_dirs` produces does).
fn dep_dir_coordinate(dep_dir: &Path) -> String {
    let parts: Vec<&str> = dep_dir
        .components()
        .rev()
        .take(3)
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if parts.len() == 3 {
        format!("{}:{}:{}", parts[2], parts[1], parts[0])
    } else {
        dep_dir.display().to_string()
    }
}

/// Resolves `rel_file`/`rel_dir` against every installed dependency
/// directory, requiring **at most one** to match. Two dependencies
/// shipping a module at the same relative path used to resolve via
/// `.find_map` — first (manifest-declaration-order) match silently wins,
/// the other is shadowed with no diagnostic of any kind. That's exactly
/// the shape of bug this project's own "no silent garbage" principle
/// (CLAUDE.md) exists to prevent, so an ambiguity is now a hard error
/// instead (#156) — a per-dependency resolution error (e.g. an empty
/// module directory) still doesn't count as a match and doesn't block
/// resolution via a different dependency, unchanged from before.
fn resolve_in_dep_dirs(
    dep_dirs: &[PathBuf],
    rel_file: &Path,
    rel_dir: &Path,
) -> Result<Option<Vec<PathBuf>>, String> {
    let matches: Vec<(&PathBuf, Vec<PathBuf>)> = dep_dirs
        .iter()
        .filter_map(|d| resolve_module_paths(d, rel_file, rel_dir).ok().flatten().map(|p| (d, p)))
        .collect();
    match matches.len() {
        0 => Ok(None),
        1 => Ok(Some(matches.into_iter().next().unwrap().1)),
        _ => {
            let coords: Vec<String> = matches.iter().map(|(d, _)| dep_dir_coordinate(d)).collect();
            // Two matches for the SAME group:artifactId:version aren't a
            // real ambiguity — a coordinate is immutable on tinox-central
            // (see pm.rs's global cache doc comments), so any two
            // installations of it are guaranteed the same content, just
            // reached via different resolution paths. This happens in
            // practice when a project directly declares a coordinate
            // dependency (→ the global ~/.tinox/repository/ cache) that's
            // ALSO reachable transitively through another dependency whose
            // own manifest still pins it via an explicit `url` (→ the
            // project-local .tinox/deps/ tree) — e.g. before every
            // already-published extended-tier stdlib package is
            // republished under the new coordinate-only manifest style.
            // Only a genuine coordinate MISMATCH is a real, hard-error
            // ambiguity (#156's original case: two unrelated dependencies
            // shipping conflicting content at the same relative path).
            if coords.iter().all(|c| c == &coords[0]) {
                return Ok(Some(matches.into_iter().next().unwrap().1));
            }
            Err(format!(
                "Ambiguous import '{}': resolves in more than one installed dependency ({}). \
                 Remove or rename one of them so their module paths don't collide.",
                rel_file.display(),
                coords.join(", "),
            ))
        }
    }
}

/// Whether an import resolved to project-local file(s) (relative to the
/// importing file's own directory) or to trusted, external content
/// (an installed dependency, or stdlib_dir()/CORE_MODULES) -- used by
/// `check_explicit_imports` (issue #194) to decide whether to recurse and
/// re-validate, or trust the target as an opaque prelude. `resolve_imports`
/// itself ignores this distinction; it merges either way.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportOrigin {
    Local,
    External,
}

/// Resolves one `import` statement to the real file(s) it refers to, in the
/// same order `resolve_imports` has always used:
/// 1. Relative to the source file's own directory (`ImportOrigin::Local`).
/// 2. Installed package dependencies (.tinox/deps/... or the global
///    ~/.tinox/repository/... cache — see resolve_in_dep_dirs).
/// 3. tinox.core.X  →  <stdlib_dir>/tinox/core/X.tnx or
///    <stdlib_dir>/tinox/core/X/*.tnx (issue #185: the full dotted
///    import path, including the "tinox"/"core" prefix itself, is
///    resolved as a literal nested path under stdlib_dir() — the
///    SAME `rel_file`/`rel_dir` built below from the whole
///    import path, no special-cased tail-stripping. This mirrors how
///    branch 2 (resolve_in_dep_dirs) already resolves the full path
///    under each dep dir, and matches what published/downloaded
///    tinox-core-ext packages already look like on disk — see
///    CLAUDE.md's namespace-mirroring migration notes) — but ONLY
///    for CORE_MODULES. `tinox.core.<mod>` for anything else is
///    extended-tier: it must have already resolved via branch 2 (a
///    declared+installed dependency); if we're here, it didn't, so
///    fail with a specific, actionable error instead of silently
///    falling through to stdlib_dir() (see CLAUDE.md's core/extended
///    stdlib split notes and the "no silent garbage" philosophy this
///    project follows throughout).
///
/// Branches 2 and 3 are both `ImportOrigin::External`.
fn resolve_import_target(
    import: &tinox_parser::ast::Import,
    base_dir: &Path,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<(Vec<PathBuf>, ImportOrigin), String> {
    // ["foo", "bar"] → "foo/bar.tnx" (single-file module) or "foo/bar/"
    // (directory module, one .tnx per top-level type) relative to base_dir.
    let mut rel_file = PathBuf::new();
    let mut rel_dir = PathBuf::new();
    for (i, seg) in import.path.iter().enumerate() {
        if i == import.path.len() - 1 {
            rel_file.push(format!("{}.tnx", seg));
            rel_dir.push(seg);
        } else {
            rel_file.push(seg);
            rel_dir.push(seg);
        }
    }

    if let Some(p) = resolve_module_paths(base_dir, &rel_file, &rel_dir)? {
        return Ok((p, ImportOrigin::Local));
    }
    // Fallback: relative to the nearest project root's src/, tests/, or the
    // manifest dir itself (the same three candidates issue #185's own
    // namespace-mirroring check already treats as valid roots) instead of
    // the importing file's own directory. Needed for a full dotted path to
    // reach a DIFFERENT namespace-mirrored directory from anywhere in the
    // project, not just from the entry file itself: a project-local import
    // resolves relative to the importing file's own directory (branch
    // above), which means a plain sibling import (`import PersonDao;` from
    // within the same directory) works from anywhere, but a full dotted
    // path (`import demo.model.Person;`) written OUTSIDE the entry file
    // has no valid relative-to-self resolution at all once that file lives
    // more than one level deep — confirmed live via the external `demo`
    // project (issue #194's own motivating example) once Phase 1 made the
    // import mandatory: `demo.dao.PersonDaoImpl` genuinely could not
    // express any working import for `demo.model.Person`. Only tried after
    // the direct relative-to-self lookup already failed, so this is purely
    // additive — it can only resolve imports that previously errored, never
    // change one that already worked.
    if let Some(root) = pm::find_project_root_from(base_dir) {
        for candidate_root in [root.join("src"), root.join("tests"), root.clone()] {
            if candidate_root == base_dir {
                continue;
            }
            if let Some(p) = resolve_module_paths(&candidate_root, &rel_file, &rel_dir)? {
                return Ok((p, ImportOrigin::Local));
            }
        }
    }
    if let Some(p) = resolve_in_dep_dirs(dep_dirs, &rel_file, &rel_dir)? {
        return Ok((p, ImportOrigin::External));
    }
    if import.path.first().map(|s| s == "tinox").unwrap_or(false) {
        if import.path.len() >= 3 && import.path[1] == "core" {
            let module = import.path[2].as_str();
            if !CORE_MODULES.contains(&module) {
                if let Some(m) = missing_deps
                    .iter()
                    .find(|m| m.group == "tinox.core" && m.artifact_id == module)
                {
                    return Err(format!(
                        "tinox.toml declares tinox.core:{}:{} but it isn't installed — run `tinox install`.",
                        m.artifact_id, m.version
                    ));
                }
                return Err(format!(
                    "Cannot resolve import 'tinox.core.{}...': '{}' is an extended-tier stdlib module, not part of the always-available core — declare it in tinox.toml:\n\n  [[dependencies]]\n  group = \"tinox.core\"\n  artifactId = \"{}\"\n  version = \"1.0.0\"\n\nthen run `tinox install`.",
                    module, module, module
                ));
            }
        }
        let dir = stdlib_dir().ok_or_else(|| {
            format!(
                "Cannot resolve stdlib import '{}': TINOX_PATH not set and dev path not found",
                rel_file.display()
            )
        })?;
        let p = resolve_module_paths(&dir, &rel_file, &rel_dir)?.ok_or_else(|| {
            format!("Cannot resolve stdlib import '{}': no such file or directory", rel_file.display())
        })?;
        return Ok((p, ImportOrigin::External));
    }
    Err(format!("Cannot resolve import '{}': file not found", rel_file.display()))
}

/// Issue #268: for a handful of built-in annotations, the module(s) they
/// need are never optional and never carry any information the reader
/// would otherwise learn from the `import` line -- there is no version of
/// a `@TinoxUIApp` class that wants a different module set. Scoped
/// deliberately narrow (see the issue's own "Design questions to settle
/// first"): only `tinox.core.websocket`/`tinox.core.http_server` for
/// `@TinoxUIApp` qualify, NOT `tinox.core.ui` itself, because `Component`
/// (from `tinox.core.ui`) is a name the user's own `@View` method always
/// writes -- implying that one away would hide exactly the kind of
/// "where does this name come from" information issue #194's explicit-
/// import rule exists to keep visible. `tinox.core.websocket`/
/// `tinox.core.http_server`, by contrast, back ONLY the compiler-
/// generated bootstrap (the WS accept loop / HTTP shell server) --
/// confirmed empirically against every real `@TinoxUIApp` example in this
/// repo, none of them ever reference a symbol from either module by name.
/// The other annotations considered in the issue (`@Http3RestController`,
/// `@Amqp10Consumer`/`@Amqp091Consumer`, `@JsonSerializable`) were
/// deliberately left out of v1: their modules' own types (`HttpContext`,
/// `Amqp10Message`/`AmqpMessage091`) ARE names real handler signatures
/// have to write, so implying them away would create exactly the same
/// tension, and `@JsonSerializable` is a resolvable stdlib `@annotation
/// class` (not a compiler built-in like the other three), not obviously
/// safe to bootstrap via the same mechanism.
fn implied_import_paths_for(decls: &[tinox_parser::Decl]) -> Vec<Vec<String>> {
    use tinox_parser::ast::DeclKind;
    let has_tinoxui_app = decls.iter().any(|d| {
        if let DeclKind::Class(c) = &d.node {
            c.annotations.iter().any(|a| a.name == "TinoxUIApp")
        } else {
            false
        }
    });
    if has_tinoxui_app {
        vec![
            vec!["tinox".to_string(), "core".to_string(), "websocket".to_string()],
            vec!["tinox".to_string(), "core".to_string(), "http_server".to_string()],
        ]
    } else {
        Vec::new()
    }
}

fn resolve_imports(
    ast: &mut tinox_parser::SourceFile,
    base_dir: &Path,
    source_path: &Path,
    visited: &mut HashSet<PathBuf>,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<(), Failure> {
    resolve_imports_into(ast, base_dir, source_path, visited, dep_dirs, missing_deps)?;
    // `extends Base<Int64>` on an entity: replaced by a concrete copy of the generic base (#563). This needs the whole
    // merged program (a file imported twice is merged only once), so it runs for the entry file, not per import.
    tinox_typecheck::annotations::expand_generic_entity_bases(&mut ast.decls).map_err(|(_class, span, message)| {
        let file = ast.decls.iter().find(|d| d.span == span).and_then(|d| d.file.as_deref().map(str::to_string));
        Failure::new("annotation", file.as_deref().or(source_path.to_str()), Some(span), message)
    })
}

fn resolve_imports_into(
    ast: &mut tinox_parser::SourceFile,
    base_dir: &Path,
    source_path: &Path,
    visited: &mut HashSet<PathBuf>,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<(), Failure> {
    let _stage = tinox_common::frontend::Stage::new("imports");
    let imports: Vec<_> = ast
        .decls
        .iter()
        .filter_map(|d| {
            if let DeclKind::Import(i) = &d.node {
                Some(i.clone())
            } else {
                None
            }
        })
        .collect();

    // Collected separately and prepended (not appended) below: the
    // typechecker does a single linear pass over decls with no forward-
    // declaration/hoisting pass for interface-implementation records
    // (`interface_implementations` is populated lazily inside `check_class`
    // as each class is visited, see tinox-typecheck/src/lib.rs) — a `main()`
    // that upcasts an imported class to an imported interface it implements
    // must see both of those decls EARLIER in the list than `main` itself,
    // otherwise `types_compatible` sees an empty implements-record and
    // rejects the assignment. Single-file programs always satisfied this by
    // convention (types declared above `main`); merging via simple `extend`
    // put every import AFTER the importing file's own decls instead, which
    // broke exactly this pattern once one-type-per-file split types and
    // their `main()` driver across separate files.
    let mut imported_decls: Vec<tinox_parser::Decl> = Vec::new();

    for import in imports {
        let (full_paths, _origin) = resolve_import_target(&import, base_dir, dep_dirs, missing_deps)
            .map_err(|e| Failure::new("import", source_path.to_str(), Some(import.span), e))?;

        for full_path in full_paths {
            if let Some(decls) = resolve_and_merge_file(&full_path, visited, dep_dirs, missing_deps)? {
                imported_decls.extend(decls);
            }
        }
    }

    // Issue #268: a handful of built-in annotations imply specific stdlib
    // modules that carry no real choice (see implied_import_paths_for's own
    // doc comment for exactly which, and why only those). Synthesized as
    // plain `Import` nodes and routed through the SAME
    // resolve_import_target/resolve_and_merge_file pair explicit imports
    // use, so an already-written explicit import of the same module is a
    // no-op here (resolve_and_merge_file's `visited` dedup already handles
    // it) -- this only ADDS to the import set, it never replaces the
    // mechanism, matching the issue's own "explicit imports must keep
    // working unchanged" requirement.
    for path in implied_import_paths_for(&ast.decls) {
        let synthetic = tinox_parser::ast::Import {
            path,
            alias: None,
            span: tinox_common::Span::dummy(),
        };
        let (full_paths, _origin) = resolve_import_target(&synthetic, base_dir, dep_dirs, missing_deps)
            .map_err(|e| Failure::new("import", source_path.to_str(), None, e))?;
        for full_path in full_paths {
            if let Some(decls) = resolve_and_merge_file(&full_path, visited, dep_dirs, missing_deps)? {
                imported_decls.extend(decls);
            }
        }
    }

    // Issue #194 Phase 2: same-namespace siblings are implicitly visible,
    // with zero `import` statement needed — same prepend-before-own-decls
    // treatment as an explicit import, via the same shared
    // resolve_and_merge_file (including this file's own `visited` entry
    // transparently excluding itself from its own sibling scan).
    for ns_path in own_namespace_paths(&ast.decls) {
        for sib_path in find_namespace_siblings(base_dir, &ns_path) {
            if let Some(decls) = resolve_and_merge_file(&sib_path, visited, dep_dirs, missing_deps)? {
                imported_decls.extend(decls);
            }
        }
    }

    // Drop Import and Module decls — they are resolved or informational only
    ast.decls
        .retain(|d| !matches!(&d.node, DeclKind::Import(_) | DeclKind::Module(_)));

    imported_decls.append(&mut ast.decls);
    ast.decls = imported_decls;

    Ok(())
}

fn parse_frontend(source: &str, path: Option<&Path>) -> Result<tinox_parser::SourceFile, Failure> {
    tinox_parser::parse_source_cached(source)
        .map_err(|error| error.into_diagnostics(path.and_then(Path::to_str)))
}

/// Reads, parses, validates, and recursively resolves one file's own
/// imports (plus, transitively, its own same-namespace siblings) — the
/// common tail shared by explicit `import` resolution and issue #194 Phase
/// 2's same-namespace sibling auto-merge in `resolve_imports` above.
/// Returns `None` if `full_path` was already visited (nothing new to
/// merge — the standard `visited`-based cycle/dedup guard this whole
/// pipeline already relies on), `Some(decls)` otherwise.
fn resolve_and_merge_file(
    full_path: &Path,
    visited: &mut HashSet<PathBuf>,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<Option<Vec<tinox_parser::Decl>>, Failure> {
    if visited.contains(full_path) {
        return Ok(None);
    }
    visited.insert(full_path.to_path_buf());

    let source = build_cache::read_to_string(full_path)
        .map_err(|e| Failure::new("io", full_path.to_str(), None, e.to_string()))?;
    let mut imported = parse_frontend(&source, Some(full_path))?;
    check_one_type_per_file(&imported.decls, full_path)
        .map_err(|e| Failure::new("source-layout", full_path.to_str(), imported.decls.first().map(|d| d.span), e))?;
    check_no_top_level_fn(&imported.decls, full_path)
        .map_err(|e| Failure::new("source-layout", full_path.to_str(), imported.decls.first().map(|d| d.span), e))?;
    check_namespace_path_matches(&imported.decls, full_path)
        .map_err(|e| Failure::new("source-layout", full_path.to_str(), imported.decls.first().map(|d| d.span), e))?;
    stamp_file_identity(&mut imported.decls, full_path);

    let imported_dir = full_path.parent().unwrap_or(Path::new(".")).to_path_buf();
    resolve_imports_into(&mut imported, &imported_dir, full_path, visited, dep_dirs, missing_deps)?;

    Ok(Some(imported.decls))
}

fn parse_into_cache(
    path: &Path,
    cache: &mut std::collections::HashMap<PathBuf, tinox_parser::SourceFile>,
) -> Result<(), Failure> {
    if cache.contains_key(path) {
        return Ok(());
    }
    let source = build_cache::read_to_string(path)
        .map_err(|e| Failure::new("io", path.to_str(), None, e.to_string()))?;
    let mut ast = parse_frontend(&source, Some(path))?;
    stamp_file_identity(&mut ast.decls, path);
    // check_explicit_imports (issue #194) validates each file independently
    // via typecheck_with_prelude, never going through resolve_imports/
    // compile_file's own synthesize_accessors call -- so a class using
    // @Getter/@Setter needs its accessors synthesized here too, or this
    // path alone would reject `p.getName()` as an undefined function even
    // though the real compile (which DOES see them) accepts it fine.
    synthesize_accessors(&mut ast, &path.to_string_lossy())?;
    // Without node ids, infer_type's memoization (Bug 50) never activates,
    // making deep method chains exponential again -- caught live via the
    // e2e regression test for that exact bug (method_chain_linear) timing
    // out under check_explicit_imports (issue #194).
    tinox_parser::assign_node_ids(&mut ast);
    cache.insert(path.to_path_buf(), ast);
    Ok(())
}

/// Parses `path` (cached) and resolves its own `import` statements one hop,
/// returning each target alongside where it came from. Shared by
/// `check_explicit_imports`'s outer per-file loop and
/// `transitive_import_closure`'s inner expansion below — both need exactly
/// "what does this one file import."
fn file_direct_imports(
    path: &Path,
    cache: &mut std::collections::HashMap<PathBuf, tinox_parser::SourceFile>,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<Vec<(PathBuf, ImportOrigin)>, Failure> {
    parse_into_cache(path, cache)?;
    let base_dir = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    let imports: Vec<tinox_parser::ast::Import> = cache[path]
        .decls
        .iter()
        .filter_map(|d| if let DeclKind::Import(i) = &d.node { Some(i.clone()) } else { None })
        .collect();

    let mut out = Vec::new();
    for import in &imports {
        let (targets, origin) = resolve_import_target(import, &base_dir, dep_dirs, missing_deps)
            .map_err(|e| Failure::new("import", path.to_str(), Some(import.span), e))?;
        for t in targets {
            parse_into_cache(&t, cache)?;
            out.push((t, origin));
        }
    }

    // Issue #194 Phase 2: same-namespace siblings are implicitly visible —
    // this check must accept exactly what resolve_imports (main compile
    // path) now actually merges in, or it would report spurious "missing
    // import" violations for names Phase 2 already made legitimately
    // visible. ImportOrigin::Local since these are project-local files
    // check_explicit_imports's outer loop must also independently validate
    // in their own right, same as an explicitly imported one.
    for ns_path in own_namespace_paths(&cache[path].decls) {
        for sib in find_namespace_siblings(&base_dir, &ns_path) {
            if sib == path {
                continue;
            }
            parse_into_cache(&sib, cache)?;
            out.push((sib, ImportOrigin::Local));
        }
    }
    Ok(out)
}

/// Shared only within one invocation and one manifest's dependency resolution.
/// Only visibility is a function of the file and its own imports. Merged programs,
/// type tables and annotation wiring must remain separate for each entry.
#[derive(Default)]
struct VisibilityChecks {
    files: HashMap<PathBuf, tinox_parser::SourceFile>,
    edges: HashMap<PathBuf, Vec<(PathBuf, ImportOrigin)>>,
    digests: HashMap<PathBuf, [u8; 32]>,
    checked: HashMap<PathBuf, Vec<tinox_common::diagnostic::Diagnostic>>,
}

impl VisibilityChecks {
    fn direct_imports(
        &mut self,
        path: &Path,
        dep_dirs: &[PathBuf],
        missing_deps: &[pm::MissingDep],
    ) -> Result<&[(PathBuf, ImportOrigin)], Failure> {
        if !self.edges.contains_key(path) {
            let imports = file_direct_imports(path, &mut self.files, dep_dirs, missing_deps)?;
            self.edges.insert(path.to_owned(), imports);
        }
        Ok(&self.edges[path])
    }
}

/// Expands `seeds` (a file's own direct imports) into the full transitive
/// closure of everything THOSE files import, recursively -- both
/// `ImportOrigin::Local` and `External` (unlike `check_explicit_imports`'s
/// outer per-file loop, which only recurses into `Local` files to decide
/// what to independently VALIDATE, this closure is only ever used to build
/// a PRELUDE set, i.e. "what's visible," so it must include the same
/// external stdlib/dependency content the importing file's own imports
/// already trust).
///
/// Needed so a file that implements/extends a type from one of its own
/// direct imports doesn't ALSO have to import that type's own supertypes
/// by hand -- e.g. `Circle.tnx` (`examples/interface_extends/`) imports
/// `IDrawable` and implements it; `IDrawable extends IShape` in a separate
/// file `IDrawable.tnx` itself imports. Circle never spells "IShape"
/// anywhere in its own source, so requiring Circle to ALSO explicitly
/// import IShape would go beyond "explicit import for every name you
/// reference" into "explicit import for every transitive supertype of
/// every type you reference" -- stricter than normal language convention
/// (Java/C# don't require this either) and not what issue #194 asked for.
fn transitive_import_closure(
    seeds: Vec<PathBuf>,
    checks: &mut VisibilityChecks,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<Vec<PathBuf>, Failure> {
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut stack = seeds;
    let mut ordered = Vec::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p.clone()) {
            continue;
        }
        ordered.push(p.clone());
        for (target, _origin) in checks.direct_imports(&p, dep_dirs, missing_deps)? {
            stack.push(target.clone());
        }
    }
    Ok(ordered)
}

/// Phase 1 of issue #194: a file may only reference names it declares
/// itself or explicitly imports directly — "some other file in the program
/// imports it transitively" (the ONLY way project-local cross-file
/// visibility has worked until now, since `resolve_imports` merges every
/// reachable file into one flat, whole-program decl list before
/// typechecking) is no longer sufficient. This is what let a file like
/// `PersonService.tnx` reference `Person`/`PersonDao`/`PersonDaoImpl`
/// without importing any of them, and it's exactly what makes tinox-lsp —
/// which only ever typechecks one open file plus its own declared
/// preludes, with no whole-program import graph to walk — unable to
/// resolve them, even though `tinox build` was fine with it.
///
/// Reuses `tinox_typecheck::typecheck_with_prelude` (already proven via
/// tinox-lsp's identical single-file-plus-preludes use) as the enforcement
/// mechanism: checking a file with the transitive closure of its own direct
/// imports (see `transitive_import_closure`) registered as prelude
/// declarations means any name the typechecker still can't resolve is, by
/// construction, a name that needed an explicit import and didn't have one.
///
/// The OUTER per-file loop below only recurses into (and independently
/// validates) files resolved as `ImportOrigin::Local` (relative to the
/// importing file's own directory). `ImportOrigin::External` targets
/// (installed dependencies, stdlib) are still included in prelude sets, but
/// never independently re-validated as their own primary target — mirroring
/// the precedent already established for the namespace-mirroring check
/// (issue #185): installed/stdlib content is pre-vetted, address-scoped,
/// immutable-per-version content this check has no business re-validating.
/// Without this split, virtually every directory-style stdlib module would
/// fail: e.g. `tinox.core.db`'s `DB.tnx` references `EntityQuery` with no
/// import of its own, relying entirely on the *consumer's* one
/// directory-level import merging both files as one unit — that's the
/// entire point of the one-type-per-file → directory-of-files convention,
/// not a bug to flag.
///
/// Runs as its own, independent traversal — deliberately not threaded
/// through `resolve_imports`'s own merge/`visited` state. The shared frontend
/// query reuses pristine parses without sharing mutable ASTs, keeping
/// `resolve_imports`'s existing, proven merge path (used by codegen)
/// completely untouched.
fn check_explicit_imports(
    entry_path: &Path,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
) -> Result<(), Failure> {
    check_visibility(entry_path, dep_dirs, missing_deps, &mut VisibilityChecks::default())
}

fn check_visibility(
    entry_path: &Path,
    dep_dirs: &[PathBuf],
    missing_deps: &[pm::MissingDep],
    checks: &mut VisibilityChecks,
) -> Result<(), Failure> {
    let _stage = tinox_common::frontend::Stage::new("visibility");
    let entry_canon = entry_path
        .canonicalize()
        .map_err(|e| format!("Cannot read '{}': {}", entry_path.display(), e))?;
    let mut queue: Vec<PathBuf> = vec![entry_canon];
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut diagnostics = Vec::new();

    while let Some(path) = queue.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        let direct = checks.direct_imports(&path, dep_dirs, missing_deps)?;
        for (target, origin) in direct {
            if *origin == ImportOrigin::Local {
                queue.push(target.clone());
            }
        }

        // Replay failures too. A successful file can still import a broken
        // local file, so keep following its local edges on a cache hit.
        if let Some(previous) = checks.checked.get(&path) {
            diagnostics.extend_from_slice(previous);
            continue;
        }
        let seeds = checks.edges[&path].iter().map(|(p, _)| p.clone()).collect();
        let prelude_paths = transitive_import_closure(seeds, checks, dep_dirs, missing_deps)?;
        let cache = &checks.files;
        let digests = &mut checks.digests;
        // Exclude `path` itself: an import cycle running back through `path`
        // (e.g. two mutually-`import`ing files, see tests/e2e/
        // inherited_static_dispatch's Base.tnx/Derived.tnx) would otherwise
        // put `path` in its own prelude set, causing `typecheck_with_prelude`
        // to call `register_declarations` on it twice — the second call's
        // plain `class_fields.insert` (not a merge) wipes out any inherited
        // fields the first `expand_class_inheritance` pass had just added,
        // producing a spurious "has no field" error. `path`'s own decls are
        // already `source` in the `typecheck_with_prelude` call below; they
        // have no business also being a prelude of themselves.
        let preludes: Vec<&tinox_parser::SourceFile> = prelude_paths
            .iter()
            .filter(|p| *p != &path)
            .filter_map(|p| cache.get(p))
            .collect();

        // Each parsed file is encoded once for the whole pass; the per-file query keys are built from digests.
        // (Encoding every prelude again for every file is quadratic in densely connected projects, #559.)
        let mut file_digest = |p: &PathBuf, file: &tinox_parser::SourceFile| -> Option<[u8; 32]> {
            if let Some(d) = digests.get(p) { return Some(*d); }
            let d = tinox_typecheck::cache::ast_digest(file)?;
            digests.insert(p.clone(), d);
            Some(d)
        };
        let prelude_digests: Option<Vec<[u8; 32]>> = prelude_paths
            .iter()
            .filter(|p| *p != &path)
            .filter_map(|p| cache.get(p).map(|file| (p, file)))
            .map(|(p, file)| file_digest(p, file))
            .collect();
        let source_digest = file_digest(&path, &cache[&path]);
        let checked = match (source_digest, prelude_digests) {
            (Some(source_digest), Some(prelude_digests)) => tinox_typecheck::cache::check_with_prelude_digests(
                &cache[&path], &source_digest, &preludes, &prelude_digests, &path.to_string_lossy()),
            _ => tinox_typecheck::cache::check_with_prelude_cached(&cache[&path], &preludes, &path.to_string_lossy()),
        };
        let start = diagnostics.len();
        if let Err(bag) = checked {
            for err in bag.errors {
                let needs_import = is_unresolved_name_error(&err.message);
                let mut diagnostic = tinox_common::diagnostic::Diagnostic::from_error(err, "type", path.to_str());
                if needs_import {
                    diagnostic.notes.push("Import error: Every cross-namespace name must be explicitly imported in the file that uses it. Add the missing `import` statement.".into());
                }
                diagnostics.push(diagnostic);
            }
        }
        checks.checked.insert(path, diagnostics[start..].to_vec());
    }

    if diagnostics.is_empty() { Ok(()) } else { Err(Failure(diagnostics)) }
}

/// Does this typechecker message describe a name that couldn't be resolved?
///
/// Classification leans on `check_explicit_imports`'s own central claim:
/// every prelude declaration is registered before checking, so a name the
/// typechecker still can't resolve is, by construction, a name that needed
/// an explicit import — and only those errors should get that function's
/// "add the missing `import`" trailer.
///
/// Matched against `Error::message` directly rather than against the
/// rendered `path:line: message` line: a message can contain `": "` itself
/// (`undefined function: foo`), so splitting the rendered form back apart
/// silently misclassifies nearly everything. The first version of this did
/// exactly that, and was caught by checking both error paths by hand
/// rather than by the code looking wrong.
///
/// Deliberately NOT included: `unknown annotation: @X`. Custom annotations
/// declared in a prelude are registered before this check runs (that is
/// what `extra_decls` is for), so reaching that message means a typo, not
/// a missing import.
fn is_unresolved_name_error(message: &str) -> bool {
    message.starts_with("undefined ") || message.starts_with("unresolved ")
}

fn prepare_program(input_path: &str) -> Result<(tinox_parser::SourceFile, tinox_typecheck::cache::CheckedProgram), Failure> {
    prepare_program_covering(input_path, &mut ProjectCheck::default())
}

#[derive(Default)]
struct ProjectCheck {
    covered: HashSet<PathBuf>,
    visibility: HashMap<Option<PathBuf>, VisibilityChecks>,
    complexity_warnings: HashSet<String>,
}

/// Like [`prepare_program`], additionally recording in `covered` every file
/// that was merged into the checked program (the entry file and everything it
/// imports), so a caller checking many entry points can skip files an earlier
/// run already covered.
fn prepare_program_covering(
    input_path: &str,
    project: &mut ProjectCheck,
) -> Result<(tinox_parser::SourceFile, tinox_typecheck::cache::CheckedProgram), Failure> {
    let source =
        build_cache::read_to_string(input_path).map_err(|e| Failure::new("io", Some(input_path), None, format!("Failed to read file: {e}")))?;

    let mut ast = parse_frontend(&source, Some(Path::new(input_path)))?;
    check_one_type_per_file(&ast.decls, Path::new(input_path))
        .map_err(|e| Failure::new("source-layout", Path::new(input_path).to_str(), ast.decls.first().map(|d| d.span), e))?;
    check_no_top_level_fn(&ast.decls, Path::new(input_path))
        .map_err(|e| Failure::new("source-layout", Path::new(input_path).to_str(), ast.decls.first().map(|d| d.span), e))?;
    check_namespace_path_matches(&ast.decls, Path::new(input_path))
        .map_err(|e| Failure::new("source-layout", Path::new(input_path).to_str(), ast.decls.first().map(|d| d.span), e))?;
    stamp_file_identity(&mut ast.decls, Path::new(input_path));

    let base_dir = Path::new(input_path)
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let mut visited = HashSet::new();
    if let Ok(canonical) = Path::new(input_path).canonicalize() {
        visited.insert(canonical);
    }
    let (dep_dirs, missing_deps) = load_dep_dirs(&base_dir)?;
    resolve_imports(&mut ast, &base_dir, Path::new(input_path), &mut visited, &dep_dirs, &missing_deps)?;
    project.covered.extend(visited);
    // No "Import error:" prefix here: this pass reports more than import
    // problems, and labels the import ones itself (see its own tail).
    let scope = pm::find_project_root_from(&base_dir);
    let checks = project.visibility.entry(scope).or_default();
    check_visibility(Path::new(input_path), &dep_dirs, &missing_deps, checks)?;
    synthesize_accessors(&mut ast, input_path)
        .map_err(|e| Failure::new("internal", Some(input_path), None, e))?;
    // NodeIds for the type table (typecheck → codegen)
    tinox_parser::assign_node_ids(&mut ast);

    let project_root = Path::new(input_path).canonicalize().ok().and_then(|entry| {
        pm::find_project_root_from(&entry).or_else(|| entry.parent().map(Path::to_path_buf))
    });
    let checked = tinox_typecheck::cache::check_program_cached(&ast, project_root.as_deref())
        .map_err(|e| Failure::errors(e.errors, "type", Some(input_path)))?;
    for warning in &checked.warnings { eprintln!("warning: {warning}"); }
    Ok((ast, checked))
}

/// Validate program-wide annotation wiring before either consumer proceeds.
fn validate_program_annotations(ast: &tinox_parser::SourceFile, ann_result: &tinox_typecheck::annotations::AnnotationProcessingResult, input_path: &str) -> Result<(), Failure> {
    fn classes<'a>(decls: &'a [tinox_parser::Decl], names: &[&str], out: &mut Vec<&'a tinox_parser::Decl>) {
        for decl in decls {
            match &decl.node {
                DeclKind::Class(class) if names.is_empty() || names.contains(&class.name.as_str()) => out.push(decl),
                DeclKind::Namespace(namespace) => classes(&namespace.decls, names, out),
                _ => {}
            }
        }
    }
    let annotation_error = |names: &[&str], message: String| {
        let mut declarations = Vec::new();
        classes(&ast.decls, names, &mut declarations);
        let primary = declarations.first();
        let mut failure = Failure::new("annotation", primary.and_then(|d| d.file.as_deref()).or(Some(input_path)), primary.map(|d| d.span), message);
        for decl in declarations.iter().skip(1) {
            if let Some(file) = &decl.file {
                failure.0[0].related.push(tinox_common::diagnostic::RelatedLocation {
                    file: file.to_string(), range: decl.span, message: "Related annotation declaration".into(),
                });
            }
        }
        failure
    };
    if let Some((class_name, message)) = tinox_typecheck::annotations::cache_errors(&ast.decls).into_iter().next() {
        return Err(annotation_error(&[class_name.as_str()], message));
    }
    if let Some((class_name, message)) = tinox_typecheck::annotations::foreign_key_errors(&ast.decls).into_iter().next() {
        return Err(annotation_error(&[class_name.as_str()], message));
    }
    if let Some((class_name, message)) = tinox_typecheck::annotations::entity_inheritance_errors(&ast.decls).into_iter().next() {
        return Err(annotation_error(&[class_name.as_str()], message));
    }
    for endpoint in &ann_result.ws_endpoints {
        if ann_result.di_components.iter().any(|component|
            component.class_name == endpoint.class_name
                && matches!(component.scope, tinox_typecheck::annotations::DiScope::HttpRequest)) {
            return Err(annotation_error(&[endpoint.class_name.as_str()],
                "@WebsocketEndpoint cannot use @HttpRequestScoped: a WebSocket connection outlives an HTTP request; use @ApplicationComponent or an unscoped endpoint".into()));
        }
    }
    let mut all_classes = Vec::new();
    classes(&ast.decls, &[], &mut all_classes);
    let main_class = all_classes.iter().find_map(|decl| match &decl.node {
        DeclKind::Class(class) if class.name == "Main" => Some(class),
        _ => None,
    });
    // @Auth("bearer"/"basic") hands the credential to `class AuthValidator { fnc validate(authType: String,
    // credential: String) -> Bool }`. Without that class in the program the generated guard rejects every request,
    // which looks like a wrong token and not like a missing class (#742).
    let guarded: Vec<_> = ann_result.route_entries.iter().filter(|r| r.auth_type.is_some()).collect();
    if let Some(first) = guarded.first() {
        let has_validator = all_classes.iter().any(|decl| matches!(&decl.node,
            DeclKind::Class(class) if class.name == "AuthValidator" && class.methods.iter().any(|m| m.name == "validate")));
        if !has_validator {
            return Err(annotation_error(&[first.class_name.as_str()], format!(
                "{} route(s) use @Auth (first: '{}.{}'), but the program defines no AuthValidator, so every request would be \
                 rejected with 401. Add `class AuthValidator {{ fnc validate(authType: String, credential: String) -> Bool }}` \
                 and make sure the entry file imports it",
                guarded.len(), first.class_name, first.method_name)));
        }
    }
    let managed = main_class.is_some_and(|c| c.annotations.iter().any(|a| a.name == "Service"));
    if managed {
        if !ann_result.cli_commands.is_empty() || !ann_result.tinoxui_apps.is_empty() {
            return Err(annotation_error(&["Main"], "@Service supports REST/HTTP3, WebSocket and AMQP services; @Command and @TinoxUIApp entry points are not supported".into()));
        }
        if ann_result
            .route_entries
            .iter()
            .any(|route| matches!(route.path.as_str(), "/health/live" | "/health/ready"))
        {
            return Err(annotation_error(&["Main"], "@Service reserves /health/live and /health/ready; use @Liveness/@Readiness contributions instead".into()));
        }
    } else if main_class.is_some() || !ann_result.cli_commands.is_empty() {
        let hook_owner = all_classes.iter().find_map(|decl| match &decl.node {
            DeclKind::Class(class)
                if class.methods.iter().any(|m| {
                    m.annotations.iter().any(|a| {
                        matches!(
                            a.name.as_str(),
                            "OnStart" | "OnStop" | "Readiness" | "Liveness"
                        )
                    })
                }) =>
            {
                Some(class.name.as_str())
            }
            _ => None,
        });
        if let Some(owner) = hook_owner {
            return Err(annotation_error(&[owner], "Lifecycle hooks require @Service on class Main (library/test definitions may be checked without activating a service)".into()));
        }
    }
    // Providers recurse before publishing singleton instances. Reject missing
    // providers and every cycle before LLVM generation or startup can fail.
    fn visit_di(index: usize, components: &[tinox_typecheck::annotations::DiComponentInfo],
                state: &mut [u8], stack: &mut Vec<String>) -> Result<(), (String, String)> {
        let component = &components[index];
        if state[index] == 2 { return Ok(()); }
        if state[index] == 1 {
            stack.push(component.class_name.clone());
            return Err((component.class_name.clone(), format!("Cyclic @Inject dependency: {}", stack.join(" -> "))));
        }
        state[index] = 1;
        stack.push(component.class_name.clone());
        for field in &component.inject_fields {
            let target = components.iter().position(|candidate| candidate.class_name == field.provider_class)
                .ok_or_else(|| (component.class_name.clone(), format!(
                    "@Inject field '{}.{}' targets '{}', which has no component scope annotation",
                    component.class_name, field.field_name, field.field_type)))?;
            visit_di(target, components, state, stack)?;
        }
        stack.pop();
        state[index] = 2;
        Ok(())
    }
    let mut state = vec![0; ann_result.di_components.len()];
    for index in 0..ann_result.di_components.len() {
        if let Err((class, message)) = visit_di(index, &ann_result.di_components, &mut state, &mut vec![]) {
            return Err(annotation_error(&[&class], message));
        }
    }
    // @Transactional needs a driver with the transaction ABI (postgres, mysql, sqlite; issues
    // #191, #531). A hard compile error otherwise, not a silent no-op. REQUIRES_NEW needs a
    // second connection, which SQLite's single serialized connection cannot provide.
    if !ann_result.transactional_methods.is_empty() {
        let driver_cfg = read_database_config();
        let driver = driver_cfg.as_ref().map(|c| c.driver.as_str()).unwrap_or("");
        if !matches!(driver, "postgres" | "mysql" | "sqlite") {
            let (class_name, method_name) = ann_result.transactional_methods.keys().next().unwrap();
            return Err(annotation_error(&[class_name.as_str()], format!(
                "'{class_name}.{method_name}' is @Transactional, but [database] driver is {} -- \
                 @Transactional supports driver = \"postgres\", \"mysql\" or \"sqlite\"",
                if driver.is_empty() { "not configured".to_string() } else { format!("\"{driver}\"") }
            )));
        }
        if driver == "sqlite" {
            if let Some(((class_name, method_name), _)) = ann_result.transactional_methods.iter().find(|(_, mode)| **mode == 2) {
                return Err(annotation_error(&[class_name.as_str()], format!(
                    "'{class_name}.{method_name}' uses @Transactional(\"REQUIRES_NEW\"), which SQLite cannot provide \
                     (one serialized connection); use \"REQUIRED\" or \"NESTED\""
                )));
            }
        }
    }
    // DB::raw(...) needs a configured driver: postgres, mysql or sqlite (#562).
    // `DB::raw` is a plain call expression, not an annotation, so it is found
    // with a dedicated AST walk.
    if let Some((class_name, method_name)) = find_db_raw_usage(&ast.decls) {
        let driver_cfg = read_database_config();
        let driver = driver_cfg.as_ref().map(|c| c.driver.as_str()).unwrap_or("");
        if !matches!(driver, "postgres" | "mysql" | "sqlite") {
            return Err(annotation_error(&[class_name.as_str()], format!(
                "'{class_name}.{method_name}' calls DB::raw(...), but [database] driver is {} -- \
                 DB::raw(...) supports driver = \"postgres\", \"mysql\" or \"sqlite\"",
                if driver.is_empty() { "not configured".to_string() } else { format!("\"{driver}\"") }
            )));
        }
    }

    // Every port this program will bind, checked against every other one.
    //
    // This used to be a @WebsocketEndpoint-only check. It covers every kind
    // now because @TinoxUIApp's ports became optional: an annotation that
    // binds two ports by default is only safe if picking those defaults
    // twice, or picking one that another component already took, is a
    // compile error rather than something you find out about at runtime.
    // And "at runtime" here does not mean a clean "address already in use"
    // -- httpServerCreateOn sets SO_REUSEPORT unconditionally, so a second
    // binder joins the first one's load-balancing group and roughly half
    // the requests silently land on the wrong component. That exact failure
    // has cost this project real debugging time more than once (see
    // CLAUDE.md's dynamic-ports section), which is why this is worth a
    // check rather than a documented caveat.
    //
    // Ports that are NOT bound are deliberately absent: the two AMQP
    // consumer kinds connect *out* to a broker, so several of them sharing
    // a host/port is the normal shape, not a mistake.
    {
        let env_port = || {
            std::env::var("TINOX_PORT")
                .ok()
                .and_then(|s| s.parse::<i64>().ok())
        };
        // (port, what owns it) -- the owner string is what the error
        // message names, so it has to read like something the user wrote.
        let mut binders: Vec<(i64, String, String)> = Vec::new();
        for e in &ann_result.ws_endpoints {
            // Mirrors emit_ws_code's own resolution exactly (explicit port,
            // else TINOX_PORT, else 8080) so this can't disagree with what
            // actually gets bound.
            let port = e.port.or_else(env_port).unwrap_or(8080);
            binders.push((port, format!("@WebsocketEndpoint class {}", e.class_name), e.class_name.clone()));
        }
        for a in &ann_result.tinoxui_apps {
            binders.push((a.http_port, format!("@TinoxUIApp class {}'s HTTP port", a.class_name), a.class_name.clone()));
            binders.push((a.ws_port, format!("@TinoxUIApp class {}'s WebSocket port", a.class_name), a.class_name.clone()));
        }
        for c in &ann_result.http3_rest_controllers {
            binders.push((c.port, format!("@Http3RestController class {}", c.class_name), c.class_name.clone()));
        }
        // The REST auto-server binds one port for every @GET/@POST/... in
        // the program (emit_route_code's `__tinox_run_http`), unless an
        // @Http3RestController takes those routes over instead.
        if !ann_result.route_entries.is_empty() && ann_result.http3_rest_controllers.is_empty() {
            binders.push((env_port().unwrap_or(8080), "the REST auto-server (@GET/@POST/...)".to_string(), ann_result.route_entries[0].class_name.clone()));
        }
        let mut by_port: std::collections::HashMap<i64, Vec<(&str, &str)>> = std::collections::HashMap::new();
        for (port, owner, class) in &binders {
            by_port.entry(*port).or_default().push((owner.as_str(), class.as_str()));
        }
        let mut collisions: Vec<(i64, Vec<(&str, &str)>)> = by_port
            .into_iter()
            // Port zero asks the OS for a separate ephemeral listener per bind.
            .filter(|(port, owners)| *port != 0 && owners.len() > 1)
            .collect();
        // HashMap iteration order is unspecified; sort so the same program
        // always fails with the same message.
        collisions.sort_by_key(|(port, _)| *port);
        if let Some((port, owners)) = collisions.first() {
            return Err(annotation_error(&owners.iter().map(|(_, class)| *class).collect::<Vec<_>>(), format!(
                "port {port} is bound by more than one component: {} -- give each one a distinct port. \
                 Two binders on one port do NOT fail loudly at runtime (SO_REUSEPORT is set), they silently split the traffic between them.",
                owners.iter().map(|(owner, _)| *owner).collect::<Vec<_>>().join(" and ")
            )));
        }
    }
    if ann_result.http3_rest_controllers.len() > 1 {
        return Err(annotation_error(&ann_result.http3_rest_controllers.iter().map(|c| c.class_name.as_str()).collect::<Vec<_>>(), format!(
            "found {} @Http3RestController classes ({}); v1 supports exactly one auto-run HTTP/3 REST controller per program",
            ann_result.http3_rest_controllers.len(),
            ann_result.http3_rest_controllers.iter().map(|e| e.class_name.as_str()).collect::<Vec<_>>().join(", ")
        )));
    }
    // @TinoxUIApp (issue #215, Phase 4): at most one class per program
    // (same v1 restriction as @Http3RestController -- multiple apps in one
    // program is architecturally ambiguous for now), and exactly one
    // @View method on that class (zero = nothing to render; more than one
    // = ambiguous which builds the tree).
    if ann_result.tinoxui_apps.len() > 1 {
        return Err(annotation_error(&ann_result.tinoxui_apps.iter().map(|c| c.class_name.as_str()).collect::<Vec<_>>(), format!(
            "found {} @TinoxUIApp classes ({}); v1 supports exactly one Tinox-UI app per program",
            ann_result.tinoxui_apps.len(),
            ann_result.tinoxui_apps.iter().map(|e| e.class_name.as_str()).collect::<Vec<_>>().join(", ")
        )));
    }
    for app in &ann_result.tinoxui_apps {
        if app.view_methods.is_empty() {
            return Err(annotation_error(&[app.class_name.as_str()], format!(
                "@TinoxUIApp class '{}' has no @View method -- exactly one method returning Component is required to build its UI",
                app.class_name
            )));
        }
        if app.view_methods.len() > 1 {
            return Err(annotation_error(&[app.class_name.as_str()], format!(
                "@TinoxUIApp class '{}' has {} @View methods ({}); exactly one is required",
                app.class_name,
                app.view_methods.len(),
                app.view_methods.join(", ")
            )));
        }
    }
    Ok(())
}

/// Shared in-memory lowering. Inspection stops here before native tools or artifacts.
fn generate_program(input_path: &str, opt: OptLevel, progress: bool) -> Result<CodeGen, Failure> {
    let (ast, checked) = prepare_program(input_path)?;
    let base_dir = Path::new(input_path).parent().unwrap_or(Path::new("."));
    let loaded_modules = loaded_tinox_core_modules(base_dir);
    let startup_banner_enabled = read_startup_banner_config();
    let dev_config = read_dev_config().unwrap_or_default();
    if progress && dev_config.enabled && opt == OptLevel::Release {
        eprintln!(
            "warning: [dev] is enabled in a release build -- the dev UI introspection API \
             will be reachable on 127.0.0.1:{} at runtime",
            dev_config.port
        );
    }
    let iface_methods = checked.interface_methods;
    let class_implements = checked.class_implements;

    // Annotation processing pass
    let annotation_stage = tinox_common::frontend::Stage::new("annotations");
    let ann_result = tinox_typecheck::annotations::process_annotations(&ast);
    drop(annotation_stage);
    validate_program_annotations(&ast, &ann_result, input_path)?;
    check_declared_exceptions(&ast)?;
    check_complexity(&ast, &mut HashSet::new())?;
    if progress {
        for warning in ann_result.deprecated_warnings.iter().chain(&ann_result.shared_state_warnings) {
            eprintln!("warning: {}", warning);
        }
        for route in &ann_result.route_entries {
            eprintln!("  route: {} {} -> {}.{}", route.method, route.path, route.class_name, route.method_name);
        }
    }
    // `class Main { fnc main() -> Int32 }` is now the mandatory program
    // entry point (shape itself is still validated with a real Span by
    // emit_class_main_entry_point in codegen) -- @Command CLI programs are
    // exempt, they dispatch via argv through their own, separately
    // generated tinox_main and were never part of this unification.
    if ann_result.cli_commands.is_empty() && !has_class_named_main(&ast.decls) {
        return Err(Failure::new("entry", Some(input_path), None, format!(
            "'{}' has no `class Main {{ fnc main() -> Int32 }}` -- every Tinox program requires this as its entry point now (create src/Main.tnx, see `tinox new` for the scaffold shape); @GET/@Http3RestController/@WebsocketEndpoint/@Amqp10Consumer/@Amqp091Consumer classes run alongside it instead of providing their own implicit main",
            input_path
        )));
    }

    let route_entries: Vec<tinox_codegen::RouteEntry> = ann_result
        .route_entries
        .iter()
        .map(|r| tinox_codegen::RouteEntry {
            http_method: r.method.clone(),
            path: r.path.clone(),
            class_name: r.class_name.clone(),
            method_name: r.method_name.clone(),
            status_code: r.status_code,
            produces: r.produces.clone(),
            consumes: r.consumes.clone(),
            auth_type: r.auth_type.clone(),
            oidc_roles: r.oidc_roles.clone(),
            blocking: r.blocking,
            is_static: r.is_static,
            params: convert_route_params(&r.params),
            return_type: r.return_type.clone(),
        })
        .collect();

    let ws_endpoints: Vec<tinox_codegen::WsEndpointEntry> = ann_result
        .ws_endpoints
        .iter()
        .map(|e| tinox_codegen::WsEndpointEntry {
            class_name: e.class_name.clone(),
            path: e.path.clone(),
            port: e.port,
            on_open: e.on_open.clone(),
            on_message: e.on_message.clone(),
            on_close: e.on_close.clone(),
        })
        .collect();

    // Multiple @Amqp10Consumer classes are fine now (Phase 4: each spawned
    // on its own thread) -- unlike @WebsocketEndpoint, several consumers
    // sharing the same broker host/port but different queues/addresses is
    // a normal, expected shape, so there is no port-collision check here.
    let amqp10_consumers: Vec<tinox_codegen::Amqp10ConsumerEntry> = ann_result
        .amqp10_consumers
        .iter()
        .map(|e| tinox_codegen::Amqp10ConsumerEntry {
            class_name: e.class_name.clone(),
            host: e.host.clone(),
            port: e.port,
            user: e.user.clone(),
            pass: e.pass.clone(),
            address: e.address.clone(),
            on_message: e.on_message.clone(),
            failure: e.failure,
        })
        .collect();

    // Same reasoning as @Amqp10Consumer above: multiple @Amqp091Consumer
    // classes against the same broker/port but different queues is normal,
    // no port-collision check needed.
    let amqp091_consumers: Vec<tinox_codegen::Amqp091ConsumerEntry> = ann_result
        .amqp091_consumers
        .iter()
        .map(|e| tinox_codegen::Amqp091ConsumerEntry {
            class_name: e.class_name.clone(),
            host: e.host.clone(),
            port: e.port,
            vhost: e.vhost.clone(),
            user: e.user.clone(),
            pass: e.pass.clone(),
            queue: e.queue.clone(),
            on_message: e.on_message.clone(),
            failure: e.failure.clone(),
        })
        .collect();

    let tinoxui_app = ann_result.tinoxui_apps.first().map(|app| tinox_codegen::TinoxUIAppEntry {
        class_name: app.class_name.clone(),
        http_port: app.http_port,
        ws_port: app.ws_port,
        view_method: app.view_methods[0].clone(),
        route_entries: app.route_entries.clone(),
    });
    // Cross-kind combos (@Http3RestController + @WebsocketEndpoint/@Amqp10Consumer/
    // @Amqp091Consumer, or any of those + plain @GET/@Path routes) used to be
    // rejected here because each auto-run kind generated its own competing
    // @tinox_main. Since emit_tinox_main_bootstrap now spawns every kind on
    // its own thread from one unified @tinox_main, they can coexist -- only
    // more than one instance of the *same* kind (checked above) is still
    // disallowed.
    let http3_rest_controller: Option<tinox_codegen::Http3RestControllerEntry> = ann_result
        .http3_rest_controllers
        .first()
        .map(|e| tinox_codegen::Http3RestControllerEntry {
            class_name: e.class_name.clone(),
            port: e.port,
            cert_path: e.cert_path.clone(),
            key_path: e.key_path.clone(),
        });

    let di_components: Vec<tinox_codegen::DiComponentInfo> = ann_result.di_components
        .iter()
        .map(|c| tinox_codegen::DiComponentInfo {
            class_name: c.class_name.clone(),
            scope: match c.scope {
                tinox_typecheck::annotations::DiScope::Application => tinox_codegen::DiScope::Application,
                tinox_typecheck::annotations::DiScope::Startup => tinox_codegen::DiScope::Startup,
                tinox_typecheck::annotations::DiScope::HttpRequest => tinox_codegen::DiScope::HttpRequest,
            },
            inject_fields: c.inject_fields.iter().map(|f| tinox_codegen::DiInjectField {
                field_name: f.field_name.clone(),
                field_type: f.field_type.clone(), provider_class: f.provider_class.clone(), qualifier: f.qualifier.clone(),
            }).collect(),
        })
        .collect();

    let _backend_stage = tinox_common::frontend::Stage::new("backend");
    let mut codegen = CodeGen::new();
    codegen.set_local_gc(native_collector()? == Collector::Tinox);
    codegen.set_debug_variables(opt == OptLevel::Debug);
    codegen.set_expr_value_types(checked.expr_types);
    codegen.set_semantic_facts(checked.semantics);
    codegen.set_interface_info(iface_methods, class_implements);
    codegen.set_loaded_modules(loaded_modules);
    codegen.set_startup_banner_enabled(startup_banner_enabled);
    codegen.set_dev_config(dev_config.enabled, dev_config.port);
    let config_fields: Vec<tinox_codegen::ConfigFieldInfo> = ann_result.config_fields
        .iter()
        .map(|f| tinox_codegen::ConfigFieldInfo {
            class_name: f.class_name.clone(),
            field_name: f.field_name.clone(),
            config_key: f.config_key.clone(),
            field_llvm_type: f.field_llvm_type.clone(),
            has_default: f.has_default,
        })
        .collect();
    let cli_commands: Vec<tinox_codegen::CliCommandInfo> = ann_result.cli_commands
        .iter()
        .map(|c| tinox_codegen::CliCommandInfo {
            class_name: c.class_name.clone(),
            cmd_name: c.cmd_name.clone(),
            description: c.description.clone(),
            version: c.version.clone(),
            options: c.options.iter().map(|o| tinox_codegen::CliOptionInfo {
                field_name: o.field_name.clone(),
                names: o.names.clone(),
                description: o.description.clone(),
                required: o.required,
                field_type: o.field_type.clone(),
            }).collect(),
            arguments: c.arguments.iter().map(|a| tinox_codegen::CliArgumentInfo {
                field_name: a.field_name.clone(),
                index: a.index,
                description: a.description.clone(),
                required: a.required,
                field_type: a.field_type.clone(),
            }).collect(),
        })
        .collect();
    let sensitive_fields: Vec<tinox_codegen::LogMaskFieldInfo> = ann_result.sensitive_fields
        .iter()
        .map(|f| tinox_codegen::LogMaskFieldInfo {
            class_name: f.class_name.clone(),
            field_name: f.field_name.clone(),
        })
        .collect();
    let masked_fields: Vec<tinox_codegen::LogMaskFieldInfo> = ann_result.masked_fields
        .iter()
        .map(|f| tinox_codegen::LogMaskFieldInfo {
            class_name: f.class_name.clone(),
            field_name: f.field_name.clone(),
        })
        .collect();
    let do_not_serialize_fields: Vec<tinox_codegen::LogMaskFieldInfo> = ann_result.do_not_serialize_fields
        .iter()
        .map(|f| tinox_codegen::LogMaskFieldInfo {
            class_name: f.class_name.clone(),
            field_name: f.field_name.clone(),
        })
        .collect();
    let metric_entries: Vec<tinox_codegen::MetricEntry> = ann_result.metric_entries
        .iter()
        .map(|m| tinox_codegen::MetricEntry {
            kind: match m.kind {
                tinox_typecheck::annotations::MetricKind::Timed   => tinox_codegen::MetricKind::Timed,
                tinox_typecheck::annotations::MetricKind::Counted => tinox_codegen::MetricKind::Counted,
                tinox_typecheck::annotations::MetricKind::Gauge   => tinox_codegen::MetricKind::Counted, // gauge on fields, handled separately
            },
            metric_name: m.metric_name.clone(),
            class_name:  m.class_name.clone(),
            fn_name:     m.fn_name.clone(),
        })
        .collect();
    codegen.set_error_map(ann_result.error_maps.clone());
    codegen.set_security_policy(ann_result.security_policy.clone());
    codegen.set_annotation_info(tinox_codegen::AnnotationInfo {
        inline_fns: ann_result.inline_functions,
        inline_meths: ann_result.inline_methods,
        routes: route_entries,
        di_components,
        log_classes: ann_result.log_classes,
        config_fields,
        cli_commands,
        sensitive_fields,
        masked_fields,
        do_not_serialize_fields,
        json_serializable_classes: ann_result.json_serializable_classes,
        metric_entries,
        transactional_methods: ann_result.transactional_methods,
    });
    codegen.set_metrics_config(read_metrics_config());
    let entity_entries: Vec<tinox_codegen::EntityEntry> = ann_result.entity_entries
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
                enum_name: f.enum_name.clone(),
            }).collect(),
        })
        .collect();
    codegen.set_entity_entries(entity_entries);
    codegen.set_ws_endpoints(ws_endpoints);
    codegen.set_amqp10_consumers(amqp10_consumers);
    codegen.set_cache_methods(ann_result.cached_methods.clone(), ann_result.evict_methods.clone());
    codegen.set_outbox_dispatchers(ann_result.outbox_dispatchers.iter().map(|d| tinox_codegen::OutboxDispatcherEntry {
        class_name: d.class_name.clone(), host: d.host.clone(), port: d.port, vhost: d.vhost.clone(), user: d.user.clone(), pass: d.pass.clone(), max_attempts: d.max_attempts, backoff_ms: d.backoff_ms,
    }).collect());
    codegen.set_scheduled_jobs(ann_result.scheduled_jobs.iter().map(|j| tinox_codegen::ScheduledJobEntry {
        class_name: j.class_name.clone(),
        method_name: j.method_name.clone(),
        cron: j.cron.clone(),
    }).collect());
    codegen.set_amqp091_consumers(amqp091_consumers);
    codegen.set_http3_rest_controller(http3_rest_controller);
    codegen.set_tinoxui_apps(tinoxui_app.into_iter().collect());
    let db_config_for_codegen = read_database_config();
    codegen.set_db_url(db_config_for_codegen.as_ref().map(|c| c.url.clone()));
    codegen.set_db_pool_size(db_config_for_codegen.as_ref().map(|c| c.pool as i64).unwrap_or(5));
    codegen.set_migration_payload(migration_payload(db_config_for_codegen.as_ref())
        .map_err(|e| Failure::new("database", Some(input_path), None, format!("changelog: {e}")))?);
    if dev_config.enabled {
        codegen.set_dev_info(
            read_project_name().unwrap_or_else(|| "app".to_string()),
            read_project_version().unwrap_or_else(|| "0.0.0".to_string()),
            env!("CARGO_PKG_VERSION").to_string(),
        );
        codegen.set_dev_config_summary_json(build_dev_config_summary_json());
        // `tinox test` takes a single positional arg as a FILE path, not a
        // project directory (collect_test_files, main.rs) -- there's no
        // "run against this directory" flag, only "run with no args,
        // scanning tests/+src/ under the nearest tinox.toml found by
        // walking up from the current directory". So `cd` into the
        // project root first and invoke it bare, letting its own
        // discovery do the work, instead of passing the root as an
        // argument (which would make it try to read the directory itself
        // as a single test file and fail with "Is a directory").
        let test_command = match (std::env::current_exe(), find_project_root()) {
            (Ok(exe), Some(root)) => format!(
                "cd {} && {} test 2>&1",
                shell_quote(&root.to_string_lossy()),
                shell_quote(&exe.to_string_lossy())
            ),
            _ => String::new(),
        };
        codegen.set_dev_test_command(test_command);
    }
    codegen
        .gen(&ast)
        .map_err(|e| Failure::errors(e.errors, "codegen", Some(input_path)))?;
    codegen
        .check_undefined_callees()
        .map_err(|e| Failure::errors(e.errors, "codegen", Some(input_path)))?;

    Ok(codegen)
}

fn compile_file(input_path: &str, output_name: &str, opt: OptLevel) -> Result<PathBuf, Failure> {
    let _stage = tinox_common::frontend::Stage::new("total-build");
    let mut build = build_cache::Build::begin(output_name)?;
    let input_guard = build_cache::InputGuard::begin();
    // Fail on an unsupported/non-native target before any work is done (#310).
    tinox_codegen::target::Target::resolve()
        .map_err(|e| Failure::new("toolchain", Some(input_path), None, e))?;
    let codegen = generate_program(input_path, opt, true)?;
    let ir = codegen.into_ir();
    let options = runtime_options().map_err(|e| Failure::new("toolchain", Some(input_path), None, e))?;
    let inputs = input_guard.snapshot();
    let flags: Vec<_> = options.flags.iter().map(String::as_str).collect();
    let link_flags: Vec<_> = options.link_flags.iter().map(String::as_str).collect();
    let mode = format!("{opt:?}");
    let fingerprint = || build_cache::fingerprint(ir.as_bytes(), &mode, &options.source, &flags, &link_flags, &inputs);
    let enabled = env::var_os("TINOX_BUILD_CACHE").is_none_or(|v| v != "0")
        && env::var_os("TINOX_RUNTIME_CACHE").is_none_or(|v| v != "0");
    let key = if enabled { fingerprint() } else { None };
    let force = env::args().any(|arg| arg == "--force");
    if let Some(executable) = build.reuse(key.as_deref(), force) { return Ok(executable); }
    build_cache::trace("miss: compiling application backend");
    let ir_path = build.ir_path();
    fs::write(&ir_path, &ir).map_err(|e| format!("Failed to write IR: {}", e))?;
    let output = build.staged_output();
    let mut linked = None;
    compile_ll_to_exe_configured(&ir_path.to_string_lossy(), &output.to_string_lossy(), opt,
        &options, key.as_ref().map(|_| &mut linked))
        .map_err(|mut failure| {
            for diagnostic in &mut failure.0 {
                if diagnostic.file.is_none() {
                    diagnostic.file = Some(Path::new(input_path).canonicalize().unwrap_or_else(|_| PathBuf::from(input_path)).to_string_lossy().into_owned());
                }
            }
            failure
        })?;
    // Compiler/header/config changes during compilation cannot create a marker
    // for an output compiled from a different native configuration.
    let key = key.filter(|key| fingerprint().as_ref() == Some(key));
    Ok(build.publish(key.as_deref(), &inputs, linked)?)
}

/// IR verifier gate: run the LLVM verifier on the generated .ll so invalid IR
/// fails immediately with a real diagnostic (instead of a bare "opt failed"/
/// "llc failed" later — or a silent miscompile in Debug mode, where opt is
/// skipped entirely). Invalid IR is always a codegen bug, never a user error.
fn verify_ir(ir_path: &str) -> Result<(), Failure> {
    let out = Command::new("opt")
        .args(["-passes=verify", "-disable-output", ir_path])
        .output();
    match out {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            let excerpt: Vec<&str> = stderr.lines().take(20).collect();
            Err(Failure::new("internal", None, None, format!(
                "internal compiler error: generated invalid LLVM IR ({})\n{}\n\
                 This is a Tinox codegen bug — please report it with the source file.",
                ir_path,
                excerpt.join("\n")
            )).with_code("TINOX-LLVM-VERIFIER"))
        }
        // opt not installed — skip the gate, the normal pipeline will complain.
        Err(_) => Ok(()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Collector { Tinox, Boehm, None }

impl Collector {
    fn links_boehm(self) -> bool {
        // No-GC diagnostic builds historically also link libgc for explicit
        // native symbols, even though runtime allocations use libc.
        self != Self::Tinox
    }
}

fn native_collector() -> Result<Collector, String> {
    let native_supported = cfg!(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"), target_env = "gnu"));
    let request = std::env::var_os("TINOX_GC");
    let flags = std::env::var("TINOX_CFLAGS").unwrap_or_default();
    select_collector(request.as_deref(), native_supported, &flags)
}

fn select_collector(request: Option<&std::ffi::OsStr>, native_supported: bool, flags: &str) -> Result<Collector, String> {
    let mut no_gc = false;
    let mut args = flags.split_whitespace();
    while let Some(arg) = args.next() {
        let (define, name) = match arg {
            "-D" | "-U" => (arg == "-D", args.next().unwrap_or("")),
            _ if arg.starts_with("-D") || arg.starts_with("-U") => (arg.starts_with("-D"), &arg[2..]),
            _ => continue,
        };
        if name.split('=').next() == Some("TINOX_NO_GC") {
            no_gc = define;
        }
    }
    let supported = native_supported && !no_gc;
    match request {
        Some(v) if v == "tinox" && !supported => Err("TINOX_GC=tinox requires a Linux x86-64 or ARM64 glibc build without TINOX_NO_GC".into()),
        Some(v) if v != "tinox" && v != "boehm" => Err("TINOX_GC must be boehm or tinox".into()),
        _ if no_gc => Ok(Collector::None),
        Some(v) if v == "boehm" => Ok(Collector::Boehm),
        _ if supported => Ok(Collector::Tinox),
        _ => Ok(Collector::Boehm),
    }
}

struct RuntimeOptions {
    target: tinox_codegen::target::Target,
    source: String,
    flags: Vec<String>,
    link_flags: Vec<String>,
}

fn runtime_options() -> Result<RuntimeOptions, String> {
    // Reject unknown/non-native targets before any artifact is produced (#310).
    let target = tinox_codegen::target::Target::resolve()?;
    let runtime_src = runtime_c_path_result()?;
    let runtime_src = runtime_src.to_string_lossy().into_owned();

    let db_cfg = read_database_config();
    let db_driver = db_cfg.as_ref().map(|c| c.driver.as_str()).unwrap_or("");

    // Extra C flags from the environment, e.g. for sanitizer runs:
    // TINOX_CFLAGS="-fsanitize=address -g -DTINOX_NO_GC" (see make asan)
    let extra_cflags: Vec<String> = std::env::var("TINOX_CFLAGS")
        .map(|v| v.split_whitespace().map(String::from).collect())
        .unwrap_or_default();

    // HTTPS/TLS server: on by default. Enables the TLS code in runtime.c
    // (-DTINOX_TLS) and links OpenSSL (-lssl -lcrypto). Opt out via
    // TINOX_TLS=0, e.g. if no OpenSSL is available to build with.
    let tls_enabled = std::env::var("TINOX_TLS").map(|v| v != "0" && v != "false").unwrap_or(true);

    // HTTP/3 (QUIC) server: opt-in, default OFF -- unlike TLS (OpenSSL is
    // near-universally installed), ngtcp2/nghttp3 are far less common on a
    // typical build machine, so defaulting this on would break `tinox
    // build` with a compile error on any system lacking them, rather than
    // the graceful runtime -1 the rest of this file's opt-out flags give.
    // Also gated on tls_enabled: ngtcp2_crypto_ossl needs OpenSSL underneath,
    // so TINOX_TLS=0 implies HTTP/3 support is unavailable regardless of
    // TINOX_HTTP3.
    let http3_enabled = tls_enabled
        && std::env::var("TINOX_HTTP3")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

    // Where does this system keep libpq-fe.h? Not the same place everywhere:
    // on this dev machine (Arch) `libpq` flattens its headers straight into
    // /usr/include, so a bare `#include <libpq-fe.h>` "just worked" there --
    // but CI (Ubuntu, PGDG's own postgresql-client apt repo) nests them
    // under /usr/include/postgresql/ instead, which clang/gcc's default
    // search path does NOT include. Found the hard way: local testing only
    // ever ran on this machine, so the CI failure (`libpq-fe.h: No such
    // file or directory`, package reported as "already the newest version")
    // was invisible until the real GitHub Actions run. `pg_config
    // --includedir` is the portable, canonical way to ask libpq itself
    // where its headers live, on any distro -- not a hardcoded guess at a
    // specific nested path.
    let pg_include_dir = if db_driver == "postgres" {
        Command::new("pg_config")
            .arg("--includedir")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    } else {
        None
    };
    let collector = native_collector()?;
    let mut runtime_flags = vec!["-O3"];
    if collector == Collector::Tinox {
        runtime_flags.push("-DTINOX_LOCAL_GC");
    }
    let pg_include_flag = pg_include_dir.as_ref().map(|d| format!("-I{d}"));
    if db_driver == "postgres" {
        runtime_flags.push("-DTINOX_DB_POSTGRES");
        if let Some(flag) = &pg_include_flag {
            runtime_flags.push(flag);
        }
    } else if db_driver == "mysql" {
        runtime_flags.push("-DTINOX_DB_MYSQL");
    } else if db_driver == "sqlite" {
        runtime_flags.push("-DTINOX_DB_SQLITE");
    }
    if tls_enabled {
        runtime_flags.push("-DTINOX_TLS");
    }
    if http3_enabled {
        runtime_flags.push("-DTINOX_HTTP3");
    }
    runtime_flags.extend(extra_cflags.iter().map(|s| s.as_str()));
    let mut link_args = vec!["-lm", "-lpthread", "-lz", "-no-pie"];
    if collector.links_boehm() {
        link_args.push("-lgc");
    }
    if db_driver == "postgres" {
        link_args.push("-lpq");
    } else if db_driver == "mysql" {
        link_args.push("-lmysqlclient");
    } else if db_driver == "sqlite" {
        link_args.push("-lsqlite3");
    }
    if tls_enabled {
        link_args.push("-lssl");
        link_args.push("-lcrypto");
    }
    if http3_enabled {
        link_args.push("-lngtcp2");
        link_args.push("-lngtcp2_crypto_ossl");
        link_args.push("-lnghttp3");
    }
    // `[native]` in tinox.toml (issue #485): user-supplied libraries,
    // objects and extra C/C++ sources. Linked after Tinox's own libraries
    // and before the TINOX_CFLAGS escape hatch.
    let native_flags: Vec<String> = match native::read_native_config()? {
        Some(cfg) => cfg.link_flags(runtime_c_path().as_deref().and_then(Path::parent))?,
        None => Vec::new(),
    };
    link_args.extend(native_flags.iter().map(|s| s.as_str()));
    link_args.extend(extra_cflags.iter().map(|s| s.as_str()));
    Ok(RuntimeOptions {
        target,
        source: runtime_src,
        flags: runtime_flags.into_iter().map(String::from).collect(),
        link_flags: link_args.into_iter().map(String::from).collect(),
    })
}

fn compile_ll_to_exe(ir_path: &str, output_name: &str, opt: OptLevel) -> Result<(), Failure> {
    compile_ll_to_exe_configured(ir_path, output_name, opt, &runtime_options()?, None)
}

fn compile_ll_to_exe_configured(ir_path: &str, output_name: &str, opt: OptLevel,
    options: &RuntimeOptions, trace: Option<&mut Option<Vec<PathBuf>>>) -> Result<(), Failure> {
    let toolchain_result = (|| -> Result<(), Failure> {
        let obj_path = format!("{}.o", output_name);

        verify_ir(ir_path)?;

        let (llc_opt_flag, opt_flag) = match opt {
            OptLevel::Release => ("-O3", "-O3"),
            OptLevel::Debug   => ("-O0", "-O0"),
        };

        // In Release mode, try opt for mid-level optimizations before llc.
        // In Debug mode skip opt entirely for faster compile times.
        let opt_available = opt == OptLevel::Release && Command::new("opt")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        let llc_input: String;
        let bc_path_opt: Option<String>;

        if opt_available {
            let bc_path = format!("{}.opt.bc", output_name);
            let opt_status = Command::new("opt")
                .args([opt_flag, "-o", &bc_path, ir_path])
                .output()
                .map_err(|e| format!("opt failed: {}", e))?;
            diagnostics::tool_output("opt", opt_status)?;
            llc_input = bc_path.clone();
            bc_path_opt = Some(bc_path);
        } else {
            llc_input = ir_path.to_string();
            bc_path_opt = None;
        }

        let llc_status = Command::new("llc")
            .args([
                llc_opt_flag,
                &format!("-march={}", options.target.llc_arch()),
                "-filetype=obj",
                "-o",
                &obj_path,
                &llc_input,
            ])
            .output()
            .map_err(|e| format!("llc failed: {}", e))?;

        diagnostics::tool_output("llc", llc_status)?;

        if let Some(bc_path) = bc_path_opt {
            let _ = fs::remove_file(&bc_path);
        }

        let runtime_src = &options.source;
        let runtime_flags: Vec<&str> = options.flags.iter().map(String::as_str).collect();
        let runtime_obj = format!("{}_runtime.o", output_name);
        let runtime_link_path = match runtime_cache::runtime_object(runtime_src, &runtime_flags)? {
            Some(path) => path.to_string_lossy().into_owned(),
            None => {
                let status = Command::new("cc")
                    .args(&runtime_flags)
                    .args(["-c", runtime_src, "-o", &runtime_obj])
                    .output()
                    .map_err(|e| format!("Failed to compile runtime: {}", e))?;
                diagnostics::tool_output("cc (runtime)", status)?;
                runtime_obj.clone()
            }
        };

        // -lz: WebSocket permessage-deflate (issue #122, RFC 7692) raw-deflate
        // wrappers in runtime.c. Unlike -lssl/-lcrypto (opt-out via TINOX_TLS,
        // since OpenSSL isn't always available in minimal build environments),
        // zlib is assumed always present — same tier as -lm/-lpthread/-lgc, no
        // opt-out needed.
        let mut link_args = vec![obj_path.as_str(), runtime_link_path.as_str(), "-o", output_name];
        link_args.extend(options.link_flags.iter().map(String::as_str));
        if let Some(trace) = trace {
            let output = Command::new("cc").args(&link_args).arg("-Wl,--trace").output()
                .map_err(|e| format!("Failed to link: {}", e))?;
            if !output.stderr.is_empty() { eprint!("{}", String::from_utf8_lossy(&output.stderr)); }
            if !output.status.success() { return diagnostics::tool_output("cc (link)", output); }
            let excluded: HashSet<PathBuf> = [&obj_path, &runtime_link_path].iter()
                .filter_map(|path| Path::new(path).canonicalize().ok()).collect();
            let mut paths = std::collections::BTreeSet::new();
            let mut complete = true;
            for line in String::from_utf8_lossy(&output.stdout).lines().filter(|s| !s.trim().is_empty()) {
                let path = Path::new(line.trim());
                match path.canonicalize() {
                    Ok(resolved) if resolved.is_file() => {
                        if !excluded.contains(&resolved) { paths.insert(path.to_path_buf()); }
                    }
                    _ => { complete = false; eprintln!("{}", line); }
                }
            }
            *trace = (complete && !paths.is_empty()).then(|| paths.into_iter().collect());
        } else {
            let status = Command::new("cc").args(&link_args).output()
                .map_err(|e| format!("Failed to link: {}", e))?;
            diagnostics::tool_output("cc (link)", status)?;
        }

        let _ = fs::remove_file(&obj_path);
        let _ = fs::remove_file(&runtime_obj);

        Ok(())
    })();
    toolchain_result.map_err(|mut failure| {
        for diagnostic in &mut failure.0 {
            if diagnostic.category == "driver" {
                diagnostic.category = "toolchain".into();
                diagnostic.code = "TINOX-TOOLCHAIN".into();
            }
        }
        failure
    })
}

#[cfg(test)]
mod one_type_per_file_tests {
    use super::*;

    fn parse_decls(src: &str) -> Vec<tinox_parser::Decl> {
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize().expect("tokenize");
        let mut parser = Parser::new(tokens);
        parser.parse().expect("parse").decls
    }


    #[test]
    fn zero_types_ok() {
        let decls = parse_decls("fn main() -> Int32 { return 0 }");
        assert!(check_one_type_per_file(&decls, Path::new("script.tnx")).is_ok());
    }

    #[test]
    fn one_type_matching_name_ok() {
        let decls = parse_decls("class Player { var hp: Int64 }");
        assert!(check_one_type_per_file(&decls, Path::new("Player.tnx")).is_ok());
    }

    #[test]
    fn one_type_mismatched_name_err() {
        let decls = parse_decls("class Player { var hp: Int64 }");
        let err = check_one_type_per_file(&decls, Path::new("player.tnx")).unwrap_err();
        assert!(err.contains("Player"), "error should name the type: {err}");
        assert!(err.contains("Player.tnx"), "error should name the required filename: {err}");
    }

    #[test]
    fn two_types_err() {
        let decls = parse_decls("class A { var x: Int64 } class B { var y: Int64 }");
        let err = check_one_type_per_file(&decls, Path::new("AB.tnx")).unwrap_err();
        assert!(err.contains('A') && err.contains('B'), "error should list both types: {err}");
    }

    #[test]
    fn namespace_wrapped_type_matching_name_ok() {
        let decls = parse_decls("namespace tinox.core.base64 { class Base64 { var x: Int64 } }");
        assert!(check_one_type_per_file(&decls, Path::new("Base64.tnx")).is_ok());
    }

    #[test]
    fn namespace_wrapped_type_mismatched_name_err() {
        let decls = parse_decls("namespace tinox.core.base64 { class Base64 { var x: Int64 } }");
        assert!(check_one_type_per_file(&decls, Path::new("base64.tnx")).is_err());
    }

    #[test]
    fn interface_and_enum_count_too() {
        let decls = parse_decls("interface Shape { fn area() -> Int64 } enum Color { Red\nBlue }");
        let err = check_one_type_per_file(&decls, Path::new("x.tnx")).unwrap_err();
        assert!(err.contains("Shape") && err.contains("Color"), "error should list both: {err}");
    }
}

#[cfg(test)]
mod namespace_path_matches_tests {
    use super::*;
    use std::fs;

    fn parse_decls(src: &str) -> Vec<tinox_parser::Decl> {
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize().expect("tokenize");
        let mut parser = Parser::new(tokens);
        parser.parse().expect("parse").decls
    }

    /// Builds a throwaway manifest dir (a `tinox.toml`, optionally a `src/`
    /// subdir) under the OS temp dir, uniquely named per test + pid so
    /// parallel `cargo test` runs never collide.
    fn make_manifest_dir(name: &str, with_src: bool) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "tinox_ns_path_test_{}_{}",
            name,
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("tinox.toml"), "[package]\ncompiler = \"2.9.11\"\nname = \"t\"\n").unwrap();
        if with_src {
            fs::create_dir_all(dir.join("src")).unwrap();
        }
        dir
    }

    fn write_file(root: &Path, rel: &str, content: &str) -> PathBuf {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        path
    }

    #[test]
    fn no_namespace_is_exempt() {
        let dir = make_manifest_dir("no_ns", true);
        let path = write_file(&dir, "src/Anywhere.tnx", "class Foo { var x: Int64 }");
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        assert!(check_namespace_path_matches(&decls, &path).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn matching_path_under_src_ok() {
        let dir = make_manifest_dir("match_src", true);
        let path = write_file(
            &dir,
            "src/tinox/core/amqp10/Amqp10Connection.tnx",
            "namespace tinox.core.amqp10 { class Amqp10Connection { var x: Int64 } }",
        );
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        assert!(check_namespace_path_matches(&decls, &path).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn matching_path_flat_no_src_ok() {
        // stdlib-ext convention: .tnx files sit directly beside tinox.toml,
        // no `src/` layer.
        let dir = make_manifest_dir("match_flat", false);
        let path = write_file(
            &dir,
            "tinox/core/amqp10/Amqp10Connection.tnx",
            "namespace tinox.core.amqp10 { class Amqp10Connection { var x: Int64 } }",
        );
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        assert!(check_namespace_path_matches(&decls, &path).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn matching_path_under_tests_ok() {
        // The tests/<namespace-path>/<TypeName>Test.tnx convention -- a
        // real gap hit live while writing the first example test: this
        // must be its own recognized root, not just checked against
        // src/ or the bare manifest dir.
        let dir = make_manifest_dir("match_tests", true);
        let path = write_file(
            &dir,
            "tests/tinox/core/amqp10/Amqp10ConnectionTest.tnx",
            "namespace tinox.core.amqp10 { class Amqp10ConnectionTest { var x: Int64 } }",
        );
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        assert!(check_namespace_path_matches(&decls, &path).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn mismatched_path_err() {
        let dir = make_manifest_dir("mismatch", true);
        let path = write_file(
            &dir,
            "src/wrong/place/Amqp10Connection.tnx",
            "namespace tinox.core.amqp10 { class Amqp10Connection { var x: Int64 } }",
        );
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        let err = check_namespace_path_matches(&decls, &path).unwrap_err();
        assert!(
            err.contains("tinox.core.amqp10"),
            "error should name the namespace: {err}"
        );
        assert!(
            err.contains(&format!(
                "{}",
                dir.join("src/tinox/core/amqp10/Amqp10Connection.tnx").display()
            )),
            "error should name the expected path: {err}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_manifest_ancestor_is_exempt() {
        // A namespaced file with no `tinox.toml` anywhere above it in the
        // filesystem -- nothing to validate against, so this must not
        // hard-fail.
        let dir = std::env::temp_dir().join(format!(
            "tinox_ns_path_test_no_manifest_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = write_file(
            &dir,
            "Whatever.tnx",
            "namespace tinox.core.amqp10 { class Amqp10Connection { var x: Int64 } }",
        );
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        assert!(check_namespace_path_matches(&decls, &path).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn installed_dependency_without_its_own_manifest_is_exempt() {
        // Reproduces a real `make check` failure: a project depends on a
        // pre-existing core-tier package published before this migration
        // (no `tinox.toml` of its own inside the installed dir). Without
        // the `.tinox` path-component guard, `find_project_root_from`
        // walks straight past it into the CONSUMING project's own
        // manifest and wrongly validates the dependency's file against
        // ITS layout instead of skipping.
        let dir = make_manifest_dir("dep_no_manifest", true);
        let dep_dir = dir.join(".tinox/deps/tinox.core/socket/1.0.0");
        let path = write_file(
            &dep_dir,
            "tinox/core/socket/Socket.tnx",
            "namespace tinox.core.socket { class Socket { var x: Int64 } }",
        );
        // No tinox.toml written anywhere under dep_dir -- matches the real
        // pre-existing package this reproduces.
        let decls = parse_decls(&fs::read_to_string(&path).unwrap());
        assert!(check_namespace_path_matches(&decls, &path).is_ok());
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod new_project_files_tests {
    use super::*;

    // #155/#159: the scaffold must produce a project that compiles and
    // tests cleanly under the one-class-per-file + mandatory
    // class-qualified-entry-point rules (#149) — not the pre-v2.0.0 bare
    // `fn main()` shape this used to generate.

    #[test]
    fn main_tnx_is_class_qualified_not_bare_fn() {
        let (_, main_tnx, _, _) = new_project_files("demo");
        assert!(main_tnx.contains("class Main"), "{main_tnx}");
        assert!(main_tnx.contains("fnc main() -> Int32"), "{main_tnx}");
        assert!(!main_tnx.trim_start().starts_with("fn main"), "{main_tnx}");
    }

    #[test]
    fn toml_declares_entry_matching_the_scaffolded_file_name() {
        let (toml, _, _, _) = new_project_files("demo");
        assert_eq!(read_project_entry(&toml), Some("src/Main.tnx".to_string()));
    }

    #[test]
    fn test_class_name_matches_its_own_scaffolded_file_name() {
        let (_, _, test_class, test_tnx) = new_project_files("demo");
        assert_eq!(test_class, "demoTests");
        assert!(test_tnx.contains(&format!("class {test_class}")), "{test_tnx}");
        // The file this content is written to (new_project) is named
        // "{test_class}.tnx" — the whole point being that the class name
        // inside the content and the file name it's written under match.
    }
}

#[cfg(test)]
mod read_project_entry_tests {
    use super::*;

    #[test]
    fn entry_field_found() {
        let toml = "[package]\ncompiler = \"2.9.11\"\nname = \"foo\"\nentry = \"src/Main.tnx\"\noutput = \"foo\"\n";
        assert_eq!(read_project_entry(toml), Some("src/Main.tnx".to_string()));
    }

    #[test]
    fn no_entry_field_returns_none() {
        let toml = "[package]\ncompiler = \"2.9.11\"\nname = \"foo\"\noutput = \"foo\"\n";
        assert_eq!(read_project_entry(toml), None);
    }

    #[test]
    fn entry_outside_package_section_ignored() {
        let toml = "[build]\nentry = \"not/this/one.tnx\"\n[package]\ncompiler = \"2.9.11\"\nname = \"foo\"\n";
        assert_eq!(read_project_entry(toml), None);
    }

    #[test]
    fn entry_field_whitespace_tolerant() {
        let toml = "[package]\ncompiler = \"2.9.11\"\nentry=\"src/Main.tnx\"\n";
        assert_eq!(read_project_entry(toml), Some("src/Main.tnx".to_string()));
    }

    // The undeclared-entry default has to stay consistent with the naming
    // rule the compiler enforces (`class Main` => `Main.tnx`). It didn't
    // once -- the default was `src/main.tnx` alone, which no conformant
    // project can have, so a no-argument `tinox build` failed in every one
    // of them (issue #257).
    #[test]
    fn undeclared_entry_prefers_capital_main_then_lowercase() {
        let toml = "[package]\ncompiler = \"2.9.11\"\nname = \"foo\"\nversion = \"0.1.0\"\n";
        assert_eq!(
            entry_candidates(toml),
            vec!["src/Main.tnx".to_string(), "src/main.tnx".to_string()]
        );
    }

    #[test]
    fn declared_entry_is_the_only_candidate() {
        // No silent fallback to a default when an explicit entry is wrong.
        let toml = "[package]\ncompiler = \"2.9.11\"\nname = \"foo\"\nentry = \"src/Cli.tnx\"\n";
        assert_eq!(entry_candidates(toml), vec!["src/Cli.tnx".to_string()]);
    }
}

#[cfg(test)]
mod no_top_level_fn_tests {
    use super::*;

    fn parse_decls(src: &str) -> Vec<tinox_parser::Decl> {
        let mut lexer = Lexer::new(src);
        let tokens = lexer.tokenize().expect("tokenize");
        let mut parser = Parser::new(tokens);
        parser.parse().expect("parse").decls
    }

    #[test]
    fn class_only_ok() {
        let decls = parse_decls("class Main { fnc main() -> Int32 { return 0 } }");
        assert!(check_no_top_level_fn(&decls, Path::new("Main.tnx")).is_ok());
    }

    #[test]
    fn top_level_fn_err() {
        let decls = parse_decls("fn main() -> Int32 { return 0 }");
        let err = check_no_top_level_fn(&decls, Path::new("main.tnx")).unwrap_err();
        assert!(err.contains("main"), "error should name the function: {err}");
    }

    #[test]
    fn multiple_top_level_fns_err() {
        let decls = parse_decls("fn helper() -> Int64 { return 1 } fn main() -> Int32 { return 0 }");
        let err = check_no_top_level_fn(&decls, Path::new("x.tnx")).unwrap_err();
        assert!(err.contains("helper") && err.contains("main"), "error should list both: {err}");
    }

    #[test]
    fn extern_fn_stays_legal() {
        // `extern fn` (StmtKind::Empty body) is an FFI binding, not a free
        // function in the issue #149 sense -- must not trip the check.
        let decls = parse_decls("extern fn tinoxSomeRuntimeFn(x: Int64) -> Int64");
        assert!(check_no_top_level_fn(&decls, Path::new("x.tnx")).is_ok());
    }

    #[test]
    fn namespace_wrapped_fn_err() {
        let decls = parse_decls("namespace tinox.core.demo { fn helper() -> Int64 { return 1 } }");
        let err = check_no_top_level_fn(&decls, Path::new("x.tnx")).unwrap_err();
        assert!(err.contains("helper"), "error should name the function: {err}");
    }
}

#[cfg(test)]
mod docker_tests {
    use super::*;

    #[test]
    fn parse_toml_array_ints() {
        assert_eq!(parse_toml_array("[8080, 9090]"), vec!["8080", "9090"]);
    }

    #[test]
    fn parse_toml_array_strings_and_trailing_comma() {
        assert_eq!(parse_toml_array("[\"libpq5\", \"foo\", ]"), vec!["libpq5", "foo"]);
    }

    #[test]
    fn parse_toml_array_empty() {
        assert_eq!(parse_toml_array("[]"), Vec::<String>::new());
    }

    #[test]
    fn gc_selection_respects_target_diagnostics_and_explicit_requests() {
        let boehm = Some(std::ffi::OsStr::new("boehm"));
        let tinox = Some(std::ffi::OsStr::new("tinox"));
        assert_eq!(select_collector(None, true, "").unwrap(), Collector::Tinox);
        assert_eq!(select_collector(None, false, "").unwrap(), Collector::Boehm);
        assert_eq!(select_collector(boehm, true, "").unwrap(), Collector::Boehm);
        assert_eq!(select_collector(None, true, "-D TINOX_CHECKED=1").unwrap(), Collector::Tinox);
        assert_eq!(select_collector(None, true, "-DTINOX_NO_GC").unwrap(), Collector::None);
        assert!(select_collector(tinox, true, "-DTINOX_NO_GC").is_err());
        assert!(select_collector(tinox, false, "").is_err());
        assert!(select_collector(Some(std::ffi::OsStr::new("other")), true, "").is_err());
    }

    #[test]
    fn runtime_packages_baseline_no_tls() {
        let pkgs = compute_runtime_packages(true, false, None, &[]);
        assert_eq!(pkgs, vec!["libgc1", "zlib1g", "ca-certificates"]);
    }

    #[test]
    fn runtime_packages_tls_adds_libssl() {
        let pkgs = compute_runtime_packages(true, true, None, &[]);
        assert!(pkgs.contains(&"libssl3".to_string()));
    }

    #[test]
    fn runtime_packages_db_driver_mapped() {
        assert!(compute_runtime_packages(true, false, Some("postgres"), &[]).contains(&"libpq5".to_string()));
        assert!(compute_runtime_packages(true, false, Some("mysql"), &[]).contains(&"libmariadb3".to_string()));
        assert!(compute_runtime_packages(true, false, Some("sqlite"), &[]).contains(&"libsqlite3-0".to_string()));
    }

    #[test]
    fn runtime_packages_extra_appended_without_duplicates() {
        let pkgs = compute_runtime_packages(true, true, None, &["libssl3".to_string(), "libfoo".to_string()]);
        assert_eq!(pkgs.iter().filter(|p| *p == "libssl3").count(), 1);
        assert!(pkgs.contains(&"libfoo".to_string()));
    }

    #[test]
    fn dockerfile_includes_expose_and_entrypoint() {
        let out = generate_dockerfile("debian:bookworm-slim", &["libgc1".to_string()], "myapp", &[8080, 9090], 10001);
        assert!(out.starts_with("FROM debian:bookworm-slim\n"));
        assert!(out.contains("RUN apt-get update"));
        // Every package line (including the last, single one here) must
        // keep its line-continuation backslash -- the `&& rm -rf ...`
        // line right after it is not a standalone RUN on its own and
        // `docker build` hard-errors on "unknown instruction: &&" if a
        // package line drops it.
        assert!(out.contains("    libgc1 \\\n"), "package line must continue with backslash:\n{out}");
        assert!(out.contains("    && rm -rf /var/lib/apt/lists/*"));
        assert!(out.contains("COPY myapp /app/myapp"));
        assert!(out.contains("EXPOSE 8080 9090"));
        assert!(out.contains("ENTRYPOINT [\"/app/myapp\"]"));
    }

    #[test]
    fn dockerfile_multi_package_all_lines_continue() {
        let out = generate_dockerfile(
            "debian:bookworm-slim",
            &["libgc1".to_string(), "zlib1g".to_string(), "libssl3".to_string()],
            "myapp",
            &[],
            10001,
        );
        for pkg in ["libgc1", "zlib1g", "libssl3"] {
            assert!(out.contains(&format!("    {pkg} \\\n")), "{pkg} line must continue with backslash:\n{out}");
        }
    }

    #[test]
    fn dockerfile_no_ports_omits_expose() {
        let out = generate_dockerfile("debian:bookworm-slim", &[], "myapp", &[], 10001);
        assert!(!out.contains("EXPOSE"));
        assert!(!out.contains("apt-get"));
    }

    #[test]
    fn flag_value_found_and_missing() {
        let args = vec!["--tag".to_string(), "myapp:v1".to_string()];
        assert_eq!(parse_flag_value(&args, "--tag"), Some("myapp:v1".to_string()));
        assert_eq!(parse_flag_value(&args, "--other"), None);
    }
}

#[cfg(test)]
mod structured_annotation_tests {
    use super::*;

    #[test]
    fn websocket_rejects_http_request_scope() {
        let source = parse_frontend("@HttpRequestScoped @WebsocketEndpoint(\"/one\", 0) class Endpoint {}", None).unwrap();
        let annotations = tinox_typecheck::annotations::process_annotations(&source);
        let failure = validate_program_annotations(&source, &annotations, "/tmp/Main.tnx").unwrap_err();
        assert!(failure.0[0].message.contains("cannot use @HttpRequestScoped"));
    }

    #[test]
    fn independent_ephemeral_listeners_do_not_collide() {
        let mut source = parse_frontend("@WebsocketEndpoint(\"/one\", 0) class First {}", None).unwrap();
        source.decls.extend(parse_frontend("@WebsocketEndpoint(\"/two\", 0) class Second {}", None).unwrap().decls);
        let annotations = tinox_typecheck::annotations::process_annotations(&source);
        validate_program_annotations(&source, &annotations, "/tmp/Main.tnx").unwrap();
    }

    #[test]
    fn port_collisions_retain_both_source_declarations() {
        let mut first = parse_frontend("@WebsocketEndpoint(\"/one\", 12345) class First {}", None).unwrap();
        let mut second = parse_frontend("@WebsocketEndpoint(\"/two\", 12345) class Second {}", None).unwrap();
        stamp_file_identity(&mut first.decls, Path::new("/tmp/First.tnx"));
        stamp_file_identity(&mut second.decls, Path::new("/tmp/Second.tnx"));
        first.decls.extend(second.decls);
        let annotations = tinox_typecheck::annotations::process_annotations(&first);
        let failure = validate_program_annotations(&first, &annotations, "/tmp/Main.tnx").unwrap_err();
        let diagnostic = &failure.0[0];
        assert_eq!(diagnostic.code, "TINOX-ANNOTATION");
        assert_eq!(diagnostic.file.as_deref(), Some("/tmp/First.tnx"));
        assert!(diagnostic.range.is_some());
        assert_eq!(diagnostic.related.len(), 1);
        assert_eq!(diagnostic.related[0].file, "/tmp/Second.tnx");
    }
}

#[cfg(test)]
mod new_project_manifest_tests {
    use super::*;

    /// `tinox new` must emit each key once: a duplicate `compiler` key is
    /// invalid TOML for every independent parser (issue #668).
    #[test]
    fn generated_manifest_has_no_duplicate_keys_and_the_current_compiler() {
        let (toml, _, _, _) = new_project_files("hello");
        let mut seen = std::collections::HashSet::new();
        for line in toml.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('[')) {
            let key = line.split('=').next().unwrap().trim().to_string();
            assert!(seen.insert(key.clone()), "duplicate key `{key}` in:\n{toml}");
        }
        assert!(toml.contains(&format!("compiler = \"{}\"", pm::COMPILER_VERSION)));
    }
}

#[cfg(test)]
mod analysis_config_tests {
    use super::*;

    #[test]
    fn no_section_means_defaults_at_error() {
        let (l, level) = parse_analysis_config("[package]\ncompiler = \"2.9.11\"\nname = \"x\"\n").unwrap();
        assert_eq!(l, tinox_typecheck::complexity::Limits::default());
        assert_eq!(level, AnalysisLevel::Error);
    }

    #[test]
    fn section_overrides_limits_and_level() {
        let (l, level) = parse_analysis_config("[analysis]\nmax_nesting = 6 # deep\nlevel = \"warn\"\n[other]\nmax_params = 1\n").unwrap();
        assert_eq!(l.max_nesting, 6);
        assert_eq!(l.max_params, 7);
        assert_eq!(level, AnalysisLevel::Warn);
    }

    #[test]
    fn invalid_values_are_hard_errors() {
        assert!(parse_analysis_config("[analysis]\nlevel = \"loud\"\n").is_err());
        assert!(parse_analysis_config("[analysis]\nmax_params = 0\n").is_err());
        assert!(parse_analysis_config("[analysis]\nmax_params = many\n").is_err());
        assert!(parse_analysis_config("[analysis]\nbogus = 1\n").is_err());
    }
}
