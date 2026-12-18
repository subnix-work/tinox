//! Project-local import resolution, shared by the compiler and tinox-lsp (#798).
//!
//! An `import a.b.C` names project source when it resolves:
//! 1. relative to the importing file's own directory, or
//! 2. failing that, below the nearest `tinox.toml`'s `src/`, `tests/` or the manifest directory
//!    itself (in that order). A directory module that is the importing file's own directory is
//!    only used when no other root resolves the path (Bug 514, #850).
//!
//! A single file `C.tnx` wins over a directory module `C/` (all `.tnx` files directly inside it,
//! sorted). Installed packages and `tinox.core.*` are resolved by the caller when this finds
//! nothing. Files of the same namespace in the same directory are visible without an import.
//!
//! [`project_order`] lists the project files a program consists of, in the order the compiler
//! merges their declarations: for each file, its imports (in source order, depth first), then its
//! same-namespace siblings, then the file itself. Every path is canonical, so a file reached by two
//! spellings (relative entry path, sibling scan) is merged once.
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use tinox_parser::ast::{Decl, DeclKind, Import, SourceFile};

/// Reads a source file. The compiler reads the disk (tracked for build fingerprints); the
/// language server prefers the unsaved buffer of an open document.
pub type Read<'a> = &'a dyn Fn(&Path) -> std::io::Result<String>;

/// `["foo", "bar"]` -> (`foo/bar.tnx`, `foo/bar`): the single-file and the directory module path.
pub fn module_rel_paths(path: &[String]) -> (PathBuf, PathBuf) {
    let rel_dir: PathBuf = path.iter().collect();
    let mut rel_file = rel_dir.clone();
    rel_file.set_extension("tnx");
    // `set_extension` would replace a dotted last segment; keep the name verbatim.
    if let Some(last) = path.last() {
        rel_file.set_file_name(format!("{last}.tnx"));
    }
    (rel_file, rel_dir)
}

/// The directory a file's relative imports resolve from. `Path::new("Main.tnx").parent()` is the
/// empty path, which `read_dir` rejects: it means the current directory.
pub fn base_dir_of(file: &Path) -> PathBuf {
    match file.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// A single file `base/rel_file`, else every `.tnx` directly in `base/rel_dir` (sorted), else
/// `None`. Paths are canonical. An existing module directory without `.tnx` files is an error.
pub fn resolve_module_paths(base: &Path, rel_file: &Path, rel_dir: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    if let Ok(p) = base.join(rel_file).canonicalize() {
        return Ok(Some(vec![p]));
    }
    let dir = base.join(rel_dir);
    if dir.is_dir() {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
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

/// Resolves `path` as project source imported from a file in `base_dir`; `Ok(None)` when it is
/// not project source (an installed package or the standard library may still provide it).
pub fn resolve_local(path: &[String], base_dir: &Path) -> Result<Option<Vec<PathBuf>>, String> {
    let base_dir = if base_dir.as_os_str().is_empty() { Path::new(".") } else { base_dir };
    let (rel_file, rel_dir) = module_rel_paths(path);
    if let Some(p) = resolve_module_paths(base_dir, &rel_file, &rel_dir)? {
        return Ok(Some(p));
    }
    // A full dotted path written anywhere in the project reaches a namespace-mirrored directory
    // below the project root (#202, #194). Only tried after the direct lookup failed.
    let absolute = base_dir.canonicalize().unwrap_or_else(|_| base_dir.to_path_buf());
    let Some(root) = crate::pm::find_project_root_from(&absolute) else { return Ok(None) };
    let mut self_hit = None;
    for candidate_root in [root.join("src"), root.join("tests"), root.clone()] {
        if candidate_root == absolute {
            continue;
        }
        if let Some(p) = resolve_module_paths(&candidate_root, &rel_file, &rel_dir)? {
            let is_own_dir = candidate_root.join(&rel_dir).canonicalize().is_ok_and(|d| d == absolute)
                && !candidate_root.join(&rel_file).is_file();
            if is_own_dir {
                self_hit.get_or_insert(p);
                continue;
            }
            return Ok(Some(p));
        }
    }
    Ok(self_hit)
}

/// Every type declared inside a `namespace` block, with its namespace path.
pub fn collect_namespaced_type_decls(decls: &[Decl]) -> Vec<(Vec<String>, &str)> {
    fn walk<'a>(decls: &'a [Decl], prefix: &[String], out: &mut Vec<(Vec<String>, &'a str)>) {
        for d in decls {
            match &d.node {
                DeclKind::Namespace(ns) => {
                    let mut segs = prefix.to_vec();
                    segs.extend(ns.name.iter().cloned());
                    walk(&ns.decls, &segs, out);
                }
                DeclKind::Class(c) if !prefix.is_empty() => out.push((prefix.to_vec(), c.name.as_str())),
                DeclKind::Interface(i) if !prefix.is_empty() => out.push((prefix.to_vec(), i.name.as_str())),
                DeclKind::Enum(e) if !prefix.is_empty() => out.push((prefix.to_vec(), e.name.as_str())),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(decls, &[], &mut out);
    out
}

/// The distinct namespace paths a file declares types in.
pub fn own_namespace_paths(decls: &[Decl]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = Vec::new();
    for (segs, _name) in collect_namespaced_type_decls(decls) {
        if !out.contains(&segs) {
            out.push(segs);
        }
    }
    out
}

/// Same-namespace siblings (#194): every `.tnx` file directly in `dir` declaring a type in
/// `ns_path`, decided by parsing it. Includes the file the scan was made for; callers skip it
/// through their visited set. Sorted, canonical paths.
pub fn find_namespace_siblings(dir: &Path, ns_path: &[String], read: Read) -> Vec<PathBuf> {
    let dir = if dir.as_os_str().is_empty() { Path::new(".") } else { dir };
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.extension().map(|e| e == "tnx").unwrap_or(false) {
            continue;
        }
        let Ok(source) = read(&p) else { continue };
        let Ok(parsed) = tinox_parser::parse_source_cached(&source) else { continue };
        if own_namespace_paths(&parsed.decls).iter().any(|s| s.as_slice() == ns_path) {
            out.push(p.canonicalize().unwrap_or(p));
        }
    }
    out.sort();
    out
}

/// The `import` declarations of a file, in source order.
pub fn imports_of(decls: &[Decl]) -> Vec<&Import> {
    decls.iter().filter_map(|d| if let DeclKind::Import(i) = &d.node { Some(i) } else { None }).collect()
}

/// An import that names project source but cannot be loaded.
#[derive(Debug, Clone)]
pub struct ImportProblem {
    /// The file containing the import (or the file that failed to load).
    pub file: PathBuf,
    pub import: Option<Import>,
    pub message: String,
}

#[derive(Default)]
pub struct ProjectOrder {
    /// Project files in the compiler's merge order, the entry file excluded, with their parsed
    /// source as read through the `Read` function.
    pub files: Vec<(PathBuf, SourceFile)>,
    /// Imports of project files that resolve neither as project source nor, as far as this
    /// module can tell, elsewhere: their first segment is not `tinox`. The compiler still checks
    /// installed packages for them; the language server checks its package directories.
    pub unresolved: Vec<(PathBuf, Import)>,
    pub problems: Vec<ImportProblem>,
}

/// The project files `entry` (located at `entry_path`) consists of; see the module documentation.
pub fn project_order(entry: &SourceFile, entry_path: &Path, read: Read) -> ProjectOrder {
    let mut walk = Walk { read, parsed: HashMap::new(), visited: HashSet::new(), out: ProjectOrder::default() };
    let canonical = entry_path.canonicalize().unwrap_or_else(|_| entry_path.to_path_buf());
    walk.visited.insert(canonical.clone());
    walk.visit(&entry.decls, &canonical);
    walk.out
}

struct Walk<'a> {
    read: Read<'a>,
    /// Each file is read and parsed once per walk, although the sibling scan and the merge both
    /// need it. `None`: unreadable (the error is recorded) or not parseable.
    parsed: HashMap<PathBuf, Option<Rc<SourceFile>>>,
    visited: HashSet<PathBuf>,
    out: ProjectOrder,
}

impl Walk<'_> {
    fn load(&mut self, path: &Path) -> Option<Rc<SourceFile>> {
        if let Some(cached) = self.parsed.get(path) {
            return cached.clone();
        }
        let parsed = match (self.read)(path) {
            Ok(source) => tinox_parser::parse_source_cached(&source).ok().map(Rc::new),
            Err(e) => {
                self.out.problems.push(ImportProblem { file: path.to_path_buf(), import: None, message: format!("Cannot read '{}': {e}", path.display()) });
                None
            }
        };
        self.parsed.insert(path.to_path_buf(), parsed.clone());
        parsed
    }

    fn siblings(&mut self, dir: &Path, ns_path: &[String]) -> Vec<PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
        let mut candidates: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "tnx"))
            .map(|p| p.canonicalize().unwrap_or(p))
            .collect();
        candidates.sort();
        candidates.retain(|p| self.load(p).is_some_and(|ast| own_namespace_paths(&ast.decls).iter().any(|s| s.as_slice() == ns_path)));
        candidates
    }

    fn visit(&mut self, decls: &[Decl], file: &Path) {
        let base = base_dir_of(file);
        for import in imports_of(decls) {
            match resolve_local(&import.path, &base) {
                Ok(Some(targets)) => {
                    for target in targets {
                        self.merge(&target);
                    }
                }
                Ok(None) => {
                    if import.path.first().map(|s| s != "tinox").unwrap_or(true) {
                        self.out.unresolved.push((file.to_path_buf(), import.clone()));
                    }
                }
                Err(message) => self.out.problems.push(ImportProblem { file: file.to_path_buf(), import: Some(import.clone()), message }),
            }
        }
        for ns in own_namespace_paths(decls) {
            for sibling in self.siblings(&base, &ns) {
                self.merge(&sibling);
            }
        }
    }

    fn merge(&mut self, target: &Path) {
        if !self.visited.insert(target.to_path_buf()) {
            return;
        }
        // A file that does not parse contributes nothing; its own diagnostics belong to it.
        let Some(ast) = self.load(target) else { return };
        self.visit(&ast.decls, target);
        self.out.files.push((target.to_path_buf(), (*ast).clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn module_paths_keep_the_last_segment_verbatim() {
        let (f, d) = module_rel_paths(&["a".into(), "b".into(), "C".into()]);
        assert_eq!(f, PathBuf::from("a/b/C.tnx"));
        assert_eq!(d, PathBuf::from("a/b/C"));
    }

    #[test]
    fn a_bare_file_name_resolves_from_the_current_directory() {
        assert_eq!(base_dir_of(Path::new("Main.tnx")), PathBuf::from("."));
        assert_eq!(base_dir_of(Path::new("src/Main.tnx")), PathBuf::from("src"));
    }
}
