//! Resolve API descriptions through the compiler's real dependency graph.
use super::*;
use serde::Serialize;
use tinox_parser::api::{self, Symbol};
use tinox_typecheck::annotations::{AnnotationInfo, AnnotationProcessor, AnnotationTarget};

#[derive(Default)]
struct Options {
    query: String,
    file: Option<String>,
    member: Option<String>,
    signatures_only: bool,
    json: bool,
    limit: usize,
}
impl Options {
    fn parse(args: &[String]) -> Result<Self, String> {
        let mut options = Self {
            limit: 40,
            ..Self::default()
        };
        let mut index = 0;
        while index < args.len() {
            let arg = &args[index];
            match arg.as_str() {
                "--json" => options.json = true,
                "--signatures-only" => options.signatures_only = true,
                "--file" | "--member" | "--limit" => {
                    index += 1;
                    let value = args
                        .get(index)
                        .filter(|s| !s.starts_with('-'))
                        .ok_or_else(|| format!("{arg} requires a value"))?;
                    match arg.as_str() {
                        "--file" => options.file = Some(value.clone()),
                        "--member" => options.member = Some(value.clone()),
                        _ => {
                            options.limit = value
                                .parse()
                                .ok()
                                .filter(|n| (1..=200).contains(n))
                                .ok_or("--limit must be between 1 and 200")?
                        }
                    }
                }
                _ if arg.starts_with('-') => return Err(format!("Unknown describe option: {arg}")),
                _ if options.query.is_empty() => options.query = arg.clone(),
                _ => {
                    return Err("Expected one symbol; use --file to select the entry source".into())
                }
            }
            index += 1;
        }
        if options.query.is_empty() {
            return Err("Usage: tinox describe <Symbol|@Annotation> [--file entry.tnx] [--member name] [--signatures-only] [--limit 1..200] [--json]".into());
        }
        if let Some((symbol, member)) = options.query.split_once("::") {
            if options.member.is_some() || member.is_empty() {
                return Err("Specify a member once, using ::member or --member".into());
            }
            options.member = Some(member.into());
            options.query = symbol.into();
        }
        Ok(options)
    }
}

#[derive(Serialize)]
struct Description {
    schema_version: u32,
    kind: &'static str,
    success: bool,
    symbol: Option<Symbol>,
    annotation: Option<AnnotationDescription>,
    checked: bool,
    signatures_only: bool,
}
#[derive(Serialize)]
struct AnnotationDescription {
    name: String,
    valid_targets: Vec<AnnotationTarget>,
    min_args: usize,
    max_args: Option<usize>,
    description: String,
}
impl From<AnnotationInfo> for AnnotationDescription {
    fn from(info: AnnotationInfo) -> Self {
        Self {
            name: info.name,
            valid_targets: info.valid_targets,
            min_args: info.min_args,
            max_args: (info.max_args != usize::MAX).then_some(info.max_args),
            description: info.description,
        }
    }
}
#[derive(Serialize)]
struct Candidate {
    qualified_name: String,
    source: String,
    required_import: Option<String>,
}
#[derive(Serialize)]
struct DescribeError {
    code: &'static str,
    message: String,
    candidates: Vec<Candidate>,
}
impl DescribeError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            candidates: vec![],
        }
    }
}
impl From<String> for DescribeError {
    fn from(message: String) -> Self {
        Self::new("TINOX-DESCRIBE", message)
    }
}
impl From<&str> for DescribeError {
    fn from(message: &str) -> Self {
        Self::from(message.to_owned())
    }
}

struct Graph {
    symbols: Vec<Symbol>,
    annotations: AnnotationProcessor,
}

fn default_entry(base: &Path) -> Result<Option<PathBuf>, String> {
    let Some(root) = pm::find_project_root_from(base) else { return Ok(None) };
    let path = root.join("tinox.toml");
    let manifest = build_cache::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(entry_candidates(&manifest).map_err(|e| format!("{}: {e}", path.display()))?
        .into_iter()
        .map(|entry| root.join(entry))
        .find(|path| path.is_file()))
}

fn import_path(path: &Path, base: &Path, dependencies: &[PathBuf]) -> String {
    let project = pm::find_project_root_from(base).unwrap_or_else(|| base.to_path_buf());
    let core = stdlib_dir();
    let mut roots = dependencies.to_vec();
    if let Some(core) = core {
        roots.push(core);
    }
    roots.extend([project.join("src"), project.join("tests"), project]);
    for root in roots {
        let root = root.canonicalize().unwrap_or(root);
        if let Ok(relative) = path.strip_prefix(&root) {
            return relative
                .with_extension("")
                .components()
                .map(|part| part.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join(".");
        }
    }
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn graph(
    roots: &[PathBuf],
    base: &Path,
    dependencies: &[PathBuf],
    missing: &[pm::MissingDep],
    validate_visibility: bool,
) -> Result<Graph, String> {
    let mut visited = HashSet::new();
    let mut program = tinox_parser::SourceFile::new(vec![]);
    for root in roots {
        let root = root
            .canonicalize()
            .map_err(|e| format!("Cannot read '{}': {e}", root.display()))?;
        if let Some(declarations) =
            resolve_and_merge_file(&root, &mut visited, dependencies, missing)?
        {
            program.decls.extend(declarations);
        }
    }
    if validate_visibility {
        for root in roots {
            check_explicit_imports(root, dependencies, missing)?;
        }
    }
    synthesize_accessors(&mut program, &roots[0].to_string_lossy())?;
    tinox_parser::assign_node_ids(&mut program);
    tinox_typecheck::cache::check_program_cached(&program, None)
        .map_err(|e| format!("Type error:\n{e}"))?;

    let mut paths: Vec<_> = visited.into_iter().collect();
    paths.sort();
    let mut symbols = vec![];
    let mut processor = AnnotationProcessor::new();
    let mut cache = std::collections::HashMap::new();
    for path in paths {
        parse_into_cache(&path, &mut cache)?;
        let source = &cache[&path];
        processor.register_source(source);
        let pristine = parse_frontend(
            &build_cache::read_to_string(&path).map_err(|e| e.to_string())?,
            Some(&path),
        )?;
        let declared = api::symbols(&pristine, &path.to_string_lossy(), "");
        let mut items = api::symbols(
            source,
            &path.to_string_lossy(),
            &import_path(&path, base, dependencies),
        );
        let package = dependencies
            .iter()
            .find(|root| path.starts_with(root.canonicalize().unwrap_or_else(|_| (*root).clone())))
            .map(|root| dep_dir_coordinate(root));
        for item in &mut items {
            item.package = package.clone();
            if let Some(original) = declared
                .iter()
                .find(|original| original.qualified_name == item.qualified_name)
            {
                for member in &mut item.members {
                    if !original
                        .members
                        .iter()
                        .any(|original| original.name == member.name)
                    {
                        member.generated = true;
                        member.range = None;
                    }
                }
            }
        }
        symbols.extend(items);
    }
    Ok(Graph {
        symbols,
        annotations: processor,
    })
}

fn matches(symbol: &Symbol, query: &str) -> bool {
    symbol.name == query
        || symbol.qualified_name == query
        || symbol.required_import.as_deref() == Some(format!("import {query}").as_str())
}
/// An exact qualified-name match wins over symbols that only share the query's import path: every
/// declaration of a file has the same `required_import`, so `tinox.core.fs.Fs` would otherwise also
/// match each `extern fn` declared next to class `Fs` and be reported as ambiguous (Bug 539).
fn lookup<'a>(graph: &'a Graph, query: &str) -> Vec<&'a Symbol> {
    let candidates: Vec<&Symbol> = graph
        .symbols
        .iter()
        .filter(|symbol| matches(symbol, query))
        .collect();
    let exact: Vec<&Symbol> = candidates
        .iter()
        .copied()
        .filter(|symbol| symbol.qualified_name == query)
        .collect();
    if exact.is_empty() { candidates } else { exact }
}

/// For an `@Entity` class, lists the typed query contract of `DB::of(Entity)` as generated members. The stub
/// class `EntityQuery` can only say `Any`; the compiler lowers these chains by shape and the type checker
/// enforces the signatures below (issue #533), so this is what tooling and AI clients should be told.
fn add_entity_query_contract(symbol: &mut Symbol) {
    if symbol.kind != "class" || !symbol.annotations.iter().any(|a| a == "@Entity" || a == "@Table") {
        return;
    }
    let t = symbol.name.clone();
    let param = |name: &str, ty: String| api::Parameter { name: name.into(), type_name: ty, annotations: vec![] };
    let mut add = |name: &str, params: Vec<api::Parameter>, ret: &str, note: &str| {
        let list = params.iter().map(|p| format!("{}: {}", p.name, p.type_name)).collect::<Vec<_>>().join(", ");
        symbol.members.push(api::Member {
            name: format!("DB::of({t}).{name}"),
            kind: "orm-query".into(),
            signature: format!("DB::of({t}).{name}({list}) -> {ret}"),
            visibility: "public".into(),
            is_static: false,
            type_parameters: vec![],
            parameters: params,
            return_type: Some(ret.into()),
            type_name: None,
            documentation: Some(note.into()),
            documentation_truncated: false,
            annotations: vec![],
            range: None,
            generated: true,
        });
    };
    add("filter", vec![param("predicate", format!("fnc({t}) -> Bool"))], "query", "== != < <= > >= on entity fields, && || !, startsWith/endsWith/contains on String fields; anything else is a compile error");
    add("orderBy", vec![param("field", format!("fnc({t}) -> field"))], "query", "ascending; the primary key is always appended as tiebreaker so pages are deterministic");
    add("orderByDesc", vec![param("field", format!("fnc({t}) -> field"))], "query", "descending, same tiebreaker rule");
    add("limit", vec![param("n", "Int literal 1..=10000".into())], "query", "required with offset; the SQL text is fixed at compile time");
    add("offset", vec![param("n", "Int literal >= 0".into())], "query", "needs limit");
    add("list", vec![], &format!("List<{t}>"), "all matching rows in the deterministic order; an empty result is an empty list");
    add("first", vec![], &t, "the first row; on no row the default entity (check count() when absence matters)");
    add("count", vec![], "Int64", "number of matching rows; the explicit absence check");
    add("save", vec![param("entity", t.clone())], &t, "INSERT when the generated id is 0 (or, with a composite key, the row does not exist), otherwise UPDATE");
    add("delete", vec![param("entity", t.clone())], "Nothing", "matches every key component");
    add("saveAll", vec![param("entities", format!("List<{t}>"))], "Nothing", "save for each element");
}

fn describe(options: &Options) -> Result<Description, DescribeError> {
    let annotation_name = options.query.strip_prefix('@');
    let query = annotation_name.unwrap_or(&options.query);
    let cwd = env::current_dir().map_err(|e| e.to_string())?;
    let entry = match &options.file {
        Some(file) => Some(PathBuf::from(file)),
        None => default_entry(&cwd)?,
    };
    let base = entry
        .as_ref()
        .and_then(|file| file.parent())
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(&cwd);
    let (dependencies, missing) = load_dep_dirs(base)?;
    let mut resolved = if let Some(entry) = &entry {
        graph(
            std::slice::from_ref(entry),
            base,
            &dependencies,
            &missing,
            true,
        )?
    } else {
        Graph {
            symbols: vec![],
            annotations: AnnotationProcessor::new(),
        }
    };
    if annotation_name.is_some() && options.member.is_some() {
        return Err("Annotations do not have selectable members".into());
    }
    let custom = lookup(&resolved, query).iter().any(|symbol| {
        symbol
            .annotations
            .iter()
            .any(|annotation| annotation == "@annotation")
    });
    let builtin = AnnotationProcessor::new();
    if !custom {
        if let Some(info) = annotation_name.and_then(|name| builtin.info(name)) {
            let mut annotation: AnnotationDescription = info.clone().into();
            if options.signatures_only {
                annotation.description.clear();
            }
            return Ok(Description {
                schema_version: 1,
                kind: "symbol_description",
                success: true,
                symbol: None,
                annotation: Some(annotation),
                checked: true,
                signatures_only: options.signatures_only,
            });
        }
    }
    if lookup(&resolved, query).is_empty() && query.contains('.') {
        let import = tinox_parser::Import {
            path: query.split('.').map(str::to_owned).collect(),
            alias: None,
            span: tinox_common::Span::dummy(),
        };
        let (roots, origin) = resolve_import_target(&import, base, &dependencies, &missing)
            .map_err(|message| DescribeError::new("TINOX-DESCRIBE-RESOLUTION", message))?;
        resolved = graph(
            &roots,
            base,
            &dependencies,
            &missing,
            origin == ImportOrigin::Local,
        )?;
    }
    let candidates = lookup(&resolved, query);
    if candidates.is_empty() {
        return Err(DescribeError::new("TINOX-DESCRIBE-UNKNOWN", format!("Unknown symbol '{}'. Use a namespace-qualified name, import its module, or select an entry with --file.", options.query)));
    }
    if candidates.len() != 1 {
        let mut failure = DescribeError::new(
            "TINOX-DESCRIBE-AMBIGUOUS",
            format!(
                "Ambiguous symbol '{}':\n{}",
                options.query,
                candidates
                    .iter()
                    .map(|symbol| format!(
                        "  {} ({}) [{}]",
                        symbol.qualified_name,
                        symbol.source,
                        symbol.required_import.as_deref().unwrap_or("entry source")
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        );
        failure.candidates = candidates
            .iter()
            .map(|symbol| Candidate {
                qualified_name: symbol.qualified_name.clone(),
                source: symbol.source.clone(),
                required_import: symbol.required_import.clone(),
            })
            .collect();
        return Err(failure);
    }
    let mut symbol = candidates[0].clone();
    add_entity_query_contract(&mut symbol);
    let mut annotation: Option<AnnotationDescription> = if annotation_name.is_some() {
        Some(
            resolved
                .annotations
                .info(&symbol.name)
                .ok_or_else(|| format!("{} is not an annotation", symbol.qualified_name))?
                .clone()
                .into(),
        )
    } else {
        None
    };
    if let Some(member) = &options.member {
        symbol.members.retain(|candidate| &candidate.name == member);
        if symbol.members.is_empty() {
            return Err(DescribeError::new(
                "TINOX-DESCRIBE-MEMBER",
                format!(
                    "{} has no declared member '{member}'",
                    symbol.qualified_name
                ),
            ));
        }
    }
    if options.signatures_only {
        if let Some(annotation) = &mut annotation {
            annotation.description.clear();
        }
    }
    symbol.omitted_members = symbol.members.len().saturating_sub(options.limit);
    symbol.members.truncate(options.limit);
    symbol.documentation_truncated = api::bound_documentation(
        &mut symbol.documentation,
        if options.signatures_only { 0 } else { 1200 },
    );
    if options.signatures_only {
        symbol.documentation = None;
        symbol.documentation_truncated = false;
    }
    for member in &mut symbol.members {
        member.documentation_truncated = api::bound_documentation(
            &mut member.documentation,
            if options.signatures_only { 0 } else { 1200 },
        );
        if options.signatures_only {
            member.documentation = None;
            member.documentation_truncated = false;
        }
    }
    Ok(Description {
        schema_version: 1,
        kind: "symbol_description",
        success: true,
        symbol: Some(symbol),
        annotation,
        checked: true,
        signatures_only: options.signatures_only,
    })
}

pub fn run(args: &[String]) {
    let json = args.iter().any(|arg| arg == "--json");
    match Options::parse(args)
        .map_err(DescribeError::from)
        .and_then(|options| describe(&options))
    {
        Ok(description) if json => println!(
            "{}",
            serde_json::to_string(&description).expect("serializable API description")
        ),
        Ok(description) => {
            if let Some(symbol) = &description.symbol {
                println!("{}", symbol.signature);
                if !description.signatures_only {
                    println!("  {}", symbol.qualified_name);
                    println!("  source: {}", symbol.source);
                    if let Some(package) = &symbol.package {
                        println!("  package: {package}");
                    }
                    if let Some(import) = &symbol.required_import {
                        println!("  {import}");
                    }
                    for annotation in &symbol.annotations {
                        println!("  {annotation}");
                    }
                    if let Some(doc) = &symbol.documentation {
                        println!(
                            "\n{doc}{}",
                            if symbol.documentation_truncated {
                                " … [documentation truncated]"
                            } else {
                                ""
                            }
                        );
                    }
                }
                for member in &symbol.members {
                    println!("  {}", member.signature);
                    if !description.signatures_only {
                        for annotation in &member.annotations {
                            println!("    {annotation}");
                        }
                        if let Some(doc) = &member.documentation {
                            println!(
                                "    {}{}",
                                doc.replace('\n', "\n    "),
                                if member.documentation_truncated {
                                    " … [documentation truncated]"
                                } else {
                                    ""
                                }
                            );
                        }
                    }
                }
                if symbol.omitted_members > 0 {
                    println!(
                        "  … {} members omitted; select --member or increase --limit",
                        symbol.omitted_members
                    );
                }
            }
            if let Some(annotation) = &description.annotation {
                println!("@{}", annotation.name);
                println!("  targets: {:?}", annotation.valid_targets);
                println!(
                    "  arguments: {}..{}",
                    annotation.min_args,
                    annotation
                        .max_args
                        .map(|max| max.to_string())
                        .unwrap_or_else(|| "unbounded".into())
                );
                if !description.signatures_only {
                    println!("  {}", annotation.description);
                }
            }
        }
        Err(message) => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({ "schema_version": 1, "kind": "symbol_description", "success": false, "error": message })
                );
            } else {
                eprintln!("error[{}]: {}", message.code, message.message);
            }
            std::process::exit(1);
        }
    }
}
