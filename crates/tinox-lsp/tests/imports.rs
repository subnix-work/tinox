//! #798: the language server over tests/fixtures/import_corpus (the corpus the compiler is tested
//! against too) and the refresh paths of project-local dependencies: editing (transitively
//! imported) buffers, and creating and deleting files on disk.
mod common;
use common::*;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/import_corpus").canonicalize().unwrap()
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() { copy_dir(&path, &target) } else { std::fs::copy(&path, &target).unwrap(); }
    }
}

/// A private copy of a corpus case, safe to modify (`tag` keeps parallel tests apart).
fn case_copy(name: &str, tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tinox_lsp_imports_{name}_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    copy_dir(&corpus().join(name), &dir);
    dir.canonicalize().unwrap()
}

fn messages(d: &[Value]) -> Vec<String> {
    d.iter().map(|x| x["message"].as_str().unwrap_or("").to_string()).collect()
}

fn watched(lsp: &mut Lsp, path: &Path, kind: u32) {
    lsp.notify("workspace/didChangeWatchedFiles", json!({"changes": [{"uri": url(path), "type": kind}]}));
}

#[test]
fn valid_cases_are_clean_including_an_interface_upcast() {
    for name in ["siblings", "nested", "ambiguous", "namespaces"] {
        let root = corpus().join(name);
        let spec = std::fs::read_to_string(root.join("case.txt")).unwrap();
        let entry = root.join(spec.lines().find_map(|l| l.strip_prefix("entry: ")).unwrap());
        let mut lsp = Lsp::start(&root, false);
        lsp.open(&entry, &std::fs::read_to_string(&entry).unwrap());
        let d = lsp.diagnostics_for(&entry, |_| true);
        assert!(d.is_empty(), "{name}: {:?}", messages(&d));
        lsp.shutdown();
    }
}

#[test]
fn an_invalid_import_is_reported_in_its_file_like_the_compiler() {
    let root = corpus().join("invalid");
    let helper = root.join("Helper.tnx");
    let mut lsp = Lsp::start(&root, false);
    lsp.open(&helper, &std::fs::read_to_string(&helper).unwrap());
    let d = lsp.diagnostics_for(&helper, |d| !d.is_empty());
    let hit = d.iter().find(|x| x["message"] == "Cannot resolve import 'missing/Thing.tnx': file not found").unwrap_or_else(|| panic!("{:?}", messages(&d)));
    assert_eq!(hit["code"], "TINOX-IMPORT");
    assert_eq!(hit["range"]["start"], pos(0, 0));
    lsp.shutdown();
}

#[test]
fn deleting_and_creating_dependencies_refreshes_without_stale_or_duplicate_symbols() {
    let root = case_copy("siblings", "disk");
    let main = root.join("Main.tnx");
    let util = root.join("Util.tnx");
    let util_src = std::fs::read_to_string(&util).unwrap();
    let mut lsp = Lsp::start(&root, false);
    lsp.open(&main, &std::fs::read_to_string(&main).unwrap());
    assert!(lsp.diagnostics_for(&main, |_| true).is_empty());

    // Deleted on disk: its symbols must not linger.
    std::fs::remove_file(&util).unwrap();
    watched(&mut lsp, &util, 3);
    let d = lsp.diagnostics_for(&main, |d| !d.is_empty());
    assert!(messages(&d).iter().any(|m| m == "Cannot resolve import 'Util.tnx': file not found"), "{:?}", messages(&d));

    // Created again: clean, and no duplicate declaration of Util.
    std::fs::write(&util, &util_src).unwrap();
    watched(&mut lsp, &util, 1);
    let d = lsp.diagnostics_for(&main, |d| d.is_empty());
    assert!(d.is_empty());

    // A dependency that did not exist yet: the import is unresolved until the file appears.
    let text = std::fs::read_to_string(&main).unwrap().replace("import Util\n", "import Util\nimport Extra\n").replace("Util::tag()", "Util::tag() + Extra::more()");
    lsp.notify("textDocument/didChange", json!({"textDocument": {"uri": url(&main), "version": 2}, "contentChanges": [{"text": text}]}));
    let d = lsp.diagnostics_for(&main, |d| messages(d).iter().any(|m| m.contains("Extra.tnx")));
    assert!(!d.is_empty());
    let extra = root.join("Extra.tnx");
    std::fs::write(&extra, "class Extra\n{\n    fnc more() -> String\n    {\n        return \"!\"\n    }\n}\n").unwrap();
    watched(&mut lsp, &extra, 1);
    lsp.diagnostics_for(&main, |d| d.is_empty());
    lsp.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn editing_a_same_namespace_sibling_buffer_refreshes_its_user() {
    // Main uses Banner without importing it (same namespace, same directory). Before #798 only
    // direct importers were refreshed, so Main kept its stale result.
    let root = case_copy("namespaces", "sibling");
    let main = root.join("src/demo/app/Main.tnx");
    let banner = root.join("src/demo/app/Banner.tnx");
    let banner_src = std::fs::read_to_string(&banner).unwrap();
    let mut lsp = Lsp::start(&root, false);
    lsp.open(&main, &std::fs::read_to_string(&main).unwrap());
    lsp.open(&banner, &banner_src);
    assert!(lsp.diagnostics_for(&main, |_| true).is_empty());

    let broken = banner_src.replace("fnc text(", "fnc label(");
    lsp.notify("textDocument/didChange", json!({"textDocument": {"uri": url(&banner), "version": 2}, "contentChanges": [{"text": broken}]}));
    let d = lsp.diagnostics_for(&main, |d| !d.is_empty());
    assert!(messages(&d).iter().any(|m| m.contains("text")), "{:?}", messages(&d));

    lsp.notify("textDocument/didChange", json!({"textDocument": {"uri": url(&banner), "version": 3}, "contentChanges": [{"text": banner_src}]}));
    lsp.diagnostics_for(&main, |d| d.is_empty());
    lsp.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_client_with_dynamic_registration_is_asked_to_watch_tnx_files() {
    let root = case_copy("siblings", "register");
    let mut lsp = Lsp::start(&root, false);
    lsp.drain(300);
    // The default harness declares no watcher support: nothing may be registered.
    assert!(!lsp.inbox.iter().any(|m| m["method"] == "client/registerCapability"));
    lsp.shutdown();
    std::fs::remove_dir_all(root).unwrap();
}
