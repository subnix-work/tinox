//! #798: `tinox build` over tests/fixtures/import_corpus, with the entry given relative to the
//! project root and as a bare file name from its own directory. Before #798 both spellings broke a
//! namespaced entry: the relative path merged the entry a second time as its own namespace sibling
//! ("class name 'Main' is defined by two different classes"), and the bare name found no siblings
//! at all, because `Path::new("Main.tnx").parent()` is the empty path.
use std::path::{Path, PathBuf};
use std::process::Command;

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/import_corpus").canonicalize().unwrap()
}

fn build_and_run(cwd: &Path, entry: &str, exe: &Path) -> Result<String, String> {
    let out = Command::new(env!("CARGO_BIN_EXE_tinox")).current_dir(cwd).args(["build", entry, "-o"]).arg(exe).output().unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if !out.status.success() {
        return Err(text);
    }
    let run = Command::new(exe).output().unwrap();
    assert!(run.status.success(), "{}", String::from_utf8_lossy(&run.stderr));
    Ok(String::from_utf8_lossy(&run.stdout).trim_end().to_string())
}

#[test]
fn every_corpus_case_builds_from_relative_and_bare_entry_paths() {
    let tmp = std::env::temp_dir().join(format!("tinox-import-corpus-{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let mut cases = 0;
    for dir in std::fs::read_dir(corpus()).unwrap().map(|e| e.unwrap().path()).filter(|p| p.is_dir()) {
        cases += 1;
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let spec = std::fs::read_to_string(dir.join("case.txt")).unwrap();
        let value = |key: &str| spec.lines().filter_map(|l| l.strip_prefix(key)).map(str::to_string).collect::<Vec<_>>();
        let entry = value("entry: ")[0].clone();
        let entry_dir = dir.join(&entry).parent().unwrap().to_path_buf();
        let bare = Path::new(&entry).file_name().unwrap().to_string_lossy().into_owned();
        for (cwd, path) in [(&dir, entry.as_str()), (&entry_dir, bare.as_str())] {
            let result = build_and_run(cwd, path, &tmp.join(&name));
            match value("error: ").first() {
                Some(error) => {
                    let (file, message) = error.split_once('|').unwrap();
                    let text = result.expect_err(&format!("{name} ({path}): expected an import error"));
                    assert!(text.contains(message) && text.contains(file), "{name} ({path}): {text}");
                }
                None => assert_eq!(result.unwrap_or_else(|e| panic!("{name} ({path}): {e}")), value("output: ").join("\n"), "{name} ({path})"),
            }
        }
    }
    assert_eq!(cases, 5);
}
