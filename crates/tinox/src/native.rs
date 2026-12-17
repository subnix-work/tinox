//! `[native]` section of `tinox.toml` (issue #485): link third-party native
//! libraries, objects and extra C/C++ sources into a Tinox program.
//!
//! ```toml
//! [native]
//! libs       = ["tinoxkde"]            # -l<name>
//! lib_dirs   = ["bridge/build"]        # -L<dir>, relative to tinox.toml
//! rpath      = ["bridge/build"]        # -Wl,-rpath,<abs dir>; `$ORIGIN/..` kept verbatim
//! pkg_config = ["Qt6Widgets"]          # pkg-config --libs (and --cflags for `sources`)
//! objects    = ["vendor/shim.o"]       # linked as-is
//! sources    = ["native/shim.c"]       # compiled (.c with cc, .cc/.cpp/.cxx with c++)
//! cflags     = ["-O2", "-Ivendor"]     # only used to compile `sources`
//! ```
//!
//! A `[native.test]` table overrides keys of `[native]` for `tinox test` only (issue #506),
//! e.g. to link a headless mock library instead of the real one.
//!
//! Every problem is a hard error with an actionable message: unknown keys,
//! missing files, a library the linker cannot find, a pkg-config package
//! that does not exist.

use sha2::{Digest, Sha256};
use crate::pm::NativeSettings;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Default, PartialEq)]
pub struct NativeConfig {
    /// Directory containing the `tinox.toml` the section came from.
    pub root: PathBuf,
    pub libs: Vec<String>,
    pub lib_dirs: Vec<PathBuf>,
    pub rpath: Vec<String>,
    pub pkg_config: Vec<String>,
    pub objects: Vec<PathBuf>,
    pub sources: Vec<PathBuf>,
    pub cflags: Vec<String>,
}

/// Only test executables inherit the per-key overrides in `[native.test]`.
pub fn resolve(settings: &NativeSettings, root: &Path, test_mode: bool) -> Option<NativeConfig> {
    let overrides = if test_mode { settings.test.as_deref() } else { None };
    let list = |field: fn(&NativeSettings) -> &Option<Vec<String>>| {
        overrides.and_then(|s| field(s).as_ref()).or_else(|| field(settings).as_ref()).cloned().unwrap_or_default()
    };
    let paths = |values: Vec<String>| values.into_iter().map(|s| root.join(s)).collect::<Vec<_>>();
    let mut config = NativeConfig {
        root: PathBuf::new(),
        libs: list(|s| &s.libs),
        lib_dirs: paths(list(|s| &s.lib_dirs)),
        rpath: list(|s| &s.rpath),
        pkg_config: list(|s| &s.pkg_config),
        objects: paths(list(|s| &s.objects)),
        sources: paths(list(|s| &s.sources)),
        cflags: list(|s| &s.cflags),
    };
    if config == NativeConfig::default() {
        return None;
    }
    config.root = root.to_path_buf();
    Some(config)
}

#[cfg(test)]
fn parse(content: &str, root: &Path, test_mode: bool) -> Result<Option<NativeConfig>, String> {
    let manifest = crate::pm::parse_manifest(content)?;
    Ok(manifest.native.as_ref().and_then(|settings| resolve(settings, root, test_mode)))
}

impl NativeConfig {
    /// Validates the configuration, compiles `sources`, and returns the
    /// extra linker arguments in link order. `runtime_dir` (the directory
    /// holding `runtime.h`) is put on the include path of compiled sources
    /// so C code can `#include <runtime.h>` for the foreign-thread API.
    pub fn link_flags(&self, runtime_dir: Option<&Path>) -> Result<Vec<String>, String> {
        for dir in &self.lib_dirs {
            if !dir.is_dir() {
                return Err(format!("[native] lib_dirs entry `{}` is not a directory", dir.display()));
            }
        }
        for obj in &self.objects {
            if !obj.is_file() {
                return Err(format!("[native] objects entry `{}` does not exist", obj.display()));
            }
        }
        for src in &self.sources {
            if !src.is_file() {
                return Err(format!("[native] sources entry `{}` does not exist", src.display()));
            }
        }

        let mut pkg_libs = Vec::new();
        let mut pkg_cflags = Vec::new();
        if let Some(dir) = runtime_dir {
            pkg_cflags.push(format!("-I{}", dir.display()));
        }
        for pkg in &self.pkg_config {
            pkg_libs.extend(pkg_config_output(pkg, "--libs")?);
            pkg_cflags.extend(pkg_config_output(pkg, "--cflags")?);
        }

        let mut flags: Vec<String> = Vec::new();
        for obj in &self.objects {
            flags.push(obj.to_string_lossy().into_owned());
        }
        let mut cxx = false;
        for src in &self.sources {
            let (obj, is_cxx) = self.compile_source(src, &pkg_cflags)?;
            cxx |= is_cxx;
            flags.push(obj.to_string_lossy().into_owned());
        }
        for dir in &self.lib_dirs {
            flags.push(format!("-L{}", dir.display()));
        }
        for entry in &self.rpath {
            // `$ORIGIN`-style entries are meant for the dynamic loader as-is.
            let value = if entry.starts_with('$') {
                entry.clone()
            } else {
                self.root.join(entry).to_string_lossy().into_owned()
            };
            flags.push(format!("-Wl,-rpath,{value}"));
        }
        for lib in &self.libs {
            self.check_lib_exists(lib)?;
            flags.push(format!("-l{lib}"));
        }
        flags.extend(pkg_libs);
        if cxx {
            flags.push("-lstdc++".into());
        }
        Ok(flags)
    }

    fn check_lib_exists(&self, lib: &str) -> Result<(), String> {
        for dir in &self.lib_dirs {
            if dir.join(format!("lib{lib}.so")).exists() || dir.join(format!("lib{lib}.a")).exists() {
                return Ok(());
            }
        }
        // Ask the compiler driver: it echoes the bare name back when the
        // file is not on its search path.
        for ext in ["so", "a"] {
            let name = format!("lib{lib}.{ext}");
            if let Ok(out) = Command::new("cc").arg(format!("-print-file-name={name}")).output() {
                let printed = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if out.status.success() && printed != name && Path::new(&printed).exists() {
                    return Ok(());
                }
            }
        }
        Err(format!(
            "[native] library `{lib}` not found (looked for lib{lib}.so / lib{lib}.a in lib_dirs and the compiler's search path); \
             check `libs`/`lib_dirs` in tinox.toml or install the development package"
        ))
    }

    /// Compiles one extra source into `<root>/.tinox/native/` and returns the
    /// object path. The object is reused when it is newer than the source and
    /// every header the compiler reported in its dependency file.
    fn compile_source(&self, src: &Path, pkg_cflags: &[String]) -> Result<(PathBuf, bool), String> {
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("");
        let (compiler, is_cxx) = match ext {
            "c" => ("cc", false),
            "cc" | "cpp" | "cxx" | "C" => ("c++", true),
            other => {
                return Err(format!(
                    "[native] sources entry `{}` has unsupported extension `.{other}` (use .c, .cc, .cpp or .cxx)",
                    src.display()
                ))
            }
        };
        let mut key = Sha256::new();
        key.update(src.to_string_lossy().as_bytes());
        key.update(compiler.as_bytes());
        for f in self.cflags.iter().chain(pkg_cflags) {
            key.update(f.as_bytes());
            key.update([0]);
        }
        let digest = key.finalize();
        let tag: String = digest.iter().take(6).map(|b| format!("{b:02x}")).collect();
        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("native");
        let out_dir = self.root.join(".tinox").join("native");
        fs::create_dir_all(&out_dir).map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
        let obj = out_dir.join(format!("{stem}-{tag}.o"));
        let dep = out_dir.join(format!("{stem}-{tag}.d"));
        if is_up_to_date(&obj, &dep, src, &self.root) {
            return Ok((obj, is_cxx));
        }
        let output = Command::new(compiler)
            .current_dir(&self.root)
            .args(["-c", "-fPIC", "-O2", "-MMD", "-MF"])
            .arg(&dep)
            .args(&self.cflags)
            .args(pkg_cflags)
            .arg(src)
            .arg("-o")
            .arg(&obj)
            .output()
            .map_err(|e| format!("failed to run {compiler} for [native] source {}: {e}", src.display()))?;
        if !output.status.success() {
            let _ = fs::remove_file(&obj);
            return Err(format!(
                "{compiler} failed for [native] source {} ({}):\n{}{}",
                src.display(),
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        Ok((obj, is_cxx))
    }
}

fn is_up_to_date(obj: &Path, dep: &Path, src: &Path, root: &Path) -> bool {
    let Ok(obj_time) = fs::metadata(obj).and_then(|m| m.modified()) else { return false };
    let newer = |p: &Path| fs::metadata(p).and_then(|m| m.modified()).map(|t| t > obj_time).unwrap_or(true);
    if newer(src) {
        return false;
    }
    let Ok(deps) = fs::read_to_string(dep) else { return false };
    // Make-style: `target.o: a.c b.h \` ... (no spaces inside paths assumed;
    // an unparsable path counts as stale so we never reuse on doubt).
    deps.replace("\\\n", " ")
        .split_whitespace()
        .skip(1)
        .all(|p| !newer(&root.join(p)))
}

fn pkg_config_output(pkg: &str, what: &str) -> Result<Vec<String>, String> {
    let out = Command::new("pkg-config")
        .arg(what)
        .arg(pkg)
        .output()
        .map_err(|e| format!("[native] pkg_config needs the `pkg-config` tool: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "[native] pkg-config package `{pkg}` not found: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).split_whitespace().map(String::from).collect())
}

/// Files whose content must be part of the build-cache fingerprint: explicit
/// objects/archives on the link line and `-l<name>` resolved through the
/// `-L` directories given alongside. System libraries found only on the
/// compiler's default path are covered by the existing toolchain hashing.
pub fn fingerprint_inputs(link_flags: &[&str]) -> Vec<PathBuf> {
    let dirs: Vec<&Path> = link_flags.iter().filter_map(|f| f.strip_prefix("-L")).map(Path::new).collect();
    let mut files = Vec::new();
    for flag in link_flags {
        if let Some(name) = flag.strip_prefix("-l") {
            for dir in &dirs {
                for ext in ["so", "a"] {
                    let p = dir.join(format!("lib{name}.{ext}"));
                    if p.is_file() {
                        files.push(p);
                    }
                }
            }
        } else if !flag.starts_with('-') && Path::new(flag).is_file() {
            files.push(PathBuf::from(flag));
        }
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_keys_and_multiline_arrays() {
        let toml = r#"
[package]
compiler = "2.9.11"
name = "x"

[native]
libs = ["a", "b"]   # trailing comment
lib_dirs = [
    "build",
    "vendor/lib",
]
rpath = ["build", "$ORIGIN/../lib"]
pkg_config = ["Qt6Widgets"]
objects = ["x.o"]
sources = ["s.c"]
cflags = ["-O1", "-Ivendor"]

[database]
driver = "sqlite"
"#;
        let cfg = parse(toml, Path::new("/proj"), false).unwrap().unwrap();
        assert_eq!(cfg.libs, ["a", "b"]);
        assert_eq!(cfg.lib_dirs, [PathBuf::from("/proj/build"), PathBuf::from("/proj/vendor/lib")]);
        assert_eq!(cfg.rpath, ["build", "$ORIGIN/../lib"]);
        assert_eq!(cfg.pkg_config, ["Qt6Widgets"]);
        assert_eq!(cfg.objects, [PathBuf::from("/proj/x.o")]);
        assert_eq!(cfg.sources, [PathBuf::from("/proj/s.c")]);
        assert_eq!(cfg.cflags, ["-O1", "-Ivendor"]);
    }

    #[test]
    fn native_test_overrides_only_in_test_mode_and_inherits_the_rest() {
        let toml = "[native]\nlibs = [\"real\"]\nlib_dirs = [\"build\"]\nrpath = [\"build\"]\n\n[native.test]\nlibs = [\"mock\"]\n";
        let build = parse(toml, Path::new("/p"), false).unwrap().unwrap();
        assert_eq!(build.libs, ["real"]);
        let test = parse(toml, Path::new("/p"), true).unwrap().unwrap();
        assert_eq!(test.libs, ["mock"]);
        assert_eq!(test.lib_dirs, [PathBuf::from("/p/build")], "not overridden: inherited");
        assert_eq!(test.rpath, ["build"]);
    }

    #[test]
    fn manifest_with_only_native_test_works_for_tests_alone() {
        let toml = "[native.test]\nlibs = [\"mock\"]\n";
        assert!(parse(toml, Path::new("/p"), false).unwrap().is_none(), "builds ignore it");
        assert_eq!(parse(toml, Path::new("/p"), true).unwrap().unwrap().libs, ["mock"]);
    }

    #[test]
    fn native_test_empty_array_clears_an_inherited_list() {
        let toml = "[native]\nlibs = ['real']\n[native.test]\nlibs = []\n";
        assert!(parse(toml, Path::new("/p"), true).unwrap().is_none());
        assert_eq!(parse(toml, Path::new("/p"), false).unwrap().unwrap().libs, ["real"]);
    }

    #[test]
    fn native_test_validates_like_native() {
        let err = parse("[native.test]\nlib = [\"a\"]\n", Path::new("/p"), true).unwrap_err();
        assert!(err.contains("native.test") && err.contains("unknown field `lib`"), "{err}");
    }

    #[test]
    fn missing_section_is_none() {
        assert!(parse("[package]\ncompiler = \"2.9.11\"\nname = \"x\"\n", Path::new("/p"), false).unwrap().is_none());
    }

    #[test]
    fn unknown_key_is_an_error() {
        let err = parse("[native]\nlib = [\"a\"]\n", Path::new("/p"), false).unwrap_err();
        assert!(err.contains("native") && err.contains("unknown field `lib`"), "{err}");
    }

    #[test]
    fn non_array_value_is_an_error() {
        let err = parse("[native]\nlibs = \"a\"\n", Path::new("/p"), false).unwrap_err();
        assert!(err.contains("native.libs") && err.contains("sequence"), "{err}");
    }

    #[test]
    fn missing_library_is_reported_clearly() {
        let cfg = NativeConfig { libs: vec!["definitely_not_a_real_lib_xyz".into()], ..Default::default() };
        let err = cfg.link_flags(None).unwrap_err();
        assert!(err.contains("library `definitely_not_a_real_lib_xyz` not found"), "{err}");
    }

    #[test]
    fn fingerprint_inputs_resolves_libs_via_dash_l() {
        let dir = std::env::temp_dir().join(format!("tinox_native_fp_{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("libfoo.so"), b"x").unwrap();
        fs::write(dir.join("bar.o"), b"x").unwrap();
        let l = format!("-L{}", dir.display());
        let o = dir.join("bar.o").to_string_lossy().into_owned();
        let files = fingerprint_inputs(&[&o, &l, "-lfoo", "-lm"]);
        assert!(files.contains(&dir.join("libfoo.so")));
        assert!(files.contains(&dir.join("bar.o")));
        assert_eq!(files.len(), 2);
        let _ = fs::remove_dir_all(&dir);
    }
}
