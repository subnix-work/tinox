//! #793 / Bug 555: the generated `@Command` entry point. Help and version, long and short
//! options, defaults, required options and arguments, missing values, conversion errors and the
//! exit status. A successful build has also passed the LLVM verifier (`verify_ir`) on the
//! generated entry.
#![cfg(unix)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tinox-cli-entry-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn build(dir: &Path, file: &str, source: &str) -> (bool, String, PathBuf) {
    fs::write(dir.join(file), source).unwrap();
    let exe = dir.join("cmd");
    let out = Command::new(env!("CARGO_BIN_EXE_tinox"))
        .args(["build", file, "-o"])
        .arg(&exe)
        .current_dir(dir)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text, exe)
}

fn run(exe: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(exe).args(args).output().unwrap();
    (
        out.status.code().expect("the command was killed by a signal"),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

const COPY: &str = r#"@Command("copy", "Copies a file", "2.1.0")
class Copy
{
    @Option("--label,-l", "Label to print", true)
    var label: String

    @Option("--times,-t", "Repetitions")
    var times: Int32 = 3

    @Option("--offset", "Offset added to the size")
    var offset: Int64 = 7

    @Option("--dry-run,-d", "Only report")
    var dry: Bool

    @Option("--note", "Optional note")
    var note: String

    @Argument(0, "Source file", true)
    var source: String

    @Argument(1, "Size")
    var size: Int64 = 10

    fn run() -> Int64
    {
        println(this.label + " " + this.source + " times=" + this.times.toString() + " size=" + (this.size + this.offset).toString() + " note=[" + this.note + "] dry=" + this.dry.toString())
        if (this.dry) { return 3 }
        return 0
    }
}
"#;

#[test]
fn options_arguments_and_usage_errors() {
    let dir = Dir::new("copy");
    let (ok, log, exe) = build(&dir.0, "Copy.tnx", COPY);
    assert!(ok, "build failed:\n{log}");

    // (argv, exit status, stdout, stderr)
    let cases: &[(&[&str], i32, &str, &str)] = &[
        (&["--label", "L", "a.txt"], 0, "L a.txt times=3 size=17 note=[] dry=false\n", ""),
        (&["-l", "L", "-t", "2", "--offset", "-5", "a.txt", "40", "--note", "n"], 0, "L a.txt times=2 size=35 note=[n] dry=false\n", ""),
        (&["a.txt", "-d", "--label", "X"], 3, "X a.txt times=3 size=17 note=[] dry=true\n", ""),
        (&["--label", "L", "--label", "M", "b"], 0, "M b times=3 size=17 note=[] dry=false\n", ""),
        (&["a.txt"], 2, "", "copy: missing required option --label\nTry 'copy --help'.\n"),
        (&["--label", "L"], 2, "", "copy: missing required argument <source>\nTry 'copy --help'.\n"),
        (&["a.txt", "--label"], 2, "", "copy: option --label needs a value\nTry 'copy --help'.\n"),
        (&["--label", "--times", "2", "a"], 2, "", "copy: option --label needs a value\nTry 'copy --help'.\n"),
        (&["-l", "L", "-t", "two", "a"], 2, "", "copy: option --times expects an integer, got 'two'\nTry 'copy --help'.\n"),
        (&["-l", "L", "-t", "3000000000", "a"], 2, "", "copy: option --times is out of range for Int32: 3000000000\nTry 'copy --help'.\n"),
        (&["-l", "L", "a", "1x"], 2, "", "copy: argument <size> expects an integer, got '1x'\nTry 'copy --help'.\n"),
        (&["-l", "L", "a", "1", "extra"], 2, "", "copy: unexpected argument 'extra'\nTry 'copy --help'.\n"),
        (&["-l", "L", "--lable", "a"], 2, "", "copy: unknown option --lable\nTry 'copy --help'.\n"),
        (&["--version"], 0, "2.1.0\n", ""),
    ];
    for (args, status, stdout, stderr) in cases {
        assert_eq!(run(&exe, args), (*status, stdout.to_string(), stderr.to_string()), "argv {args:?}");
    }

    // Help wins over validation (nothing required is given here) and lists every entry.
    for flag in ["--help", "-h"] {
        let (status, stdout, stderr) = run(&exe, &[flag, "--bogus"]);
        assert_eq!((status, stderr.as_str()), (0, ""), "{flag}");
        for line in ["Copies a file", "Usage: copy [options]", "-l, --label", "-t, --times", "--offset", "-d, --dry-run", "<source>", "<size>", "Version: 2.1.0"] {
            assert!(stdout.contains(line), "{flag}: help lacks {line:?}:\n{stdout}");
        }
    }
}

#[test]
fn greet_example_defaults_and_errors() {
    let dir = Dir::new("greet");
    let source = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/GreetCommand.tnx")).unwrap();
    let (ok, log, exe) = build(&dir.0, "GreetCommand.tnx", &source);
    assert!(ok, "build failed:\n{log}");
    assert_eq!(run(&exe, &[]), (0, "Hello, World!\n".into(), String::new()));
    assert_eq!(run(&exe, &["-n", "Ada", "--count", "2", "-l"]), (0, "HELLO, ADA!\nHELLO, ADA!\n".into(), String::new()));
    assert_eq!(run(&exe, &["--name"]), (2, String::new(), "greet: option --name needs a value\nTry 'greet --help'.\n".into()));
    assert_eq!(
        run(&exe, &["--count", "abc"]),
        (2, String::new(), "greet: option --count expects an integer, got 'abc'\nTry 'greet --help'.\n".into())
    );
}

#[test]
fn invalid_commands_are_compile_errors() {
    let dir = Dir::new("invalid");
    let cases = [
        ("@Option(\"--ratio\", \"r\")\n    var ratio: Float64 = 1.5", "must be Bool, String, Int64 or Int32"),
        ("@Argument(0, \"flag\")\n    var flag: Bool", "cannot be Bool"),
        ("@Option(\"--quiet\", \"q\", true)\n    var quiet: Bool", "cannot be required"),
        ("@Option(\"name\", \"n\")\n    var name: String", "needs names like"),
        ("@Option(\"--help\", \"h\")\n    var help: Bool", "redefines a built-in flag"),
    ];
    for (field, message) in cases {
        let source = format!("@Command(\"bad\", \"d\", \"1\")\nclass Bad\n{{\n    {field}\n\n    fn run() -> Int64 {{ return 0 }}\n}}\n");
        let (ok, log, _) = build(&dir.0, "Bad.tnx", &source);
        assert!(!ok && log.contains(message), "{field}: expected {message:?}:\n{log}");
    }
    let no_run = "@Command(\"bad\", \"d\", \"1\")\nclass Bad\n{\n    fn go() -> Int64 { return 0 }\n}\n";
    let (ok, log, _) = build(&dir.0, "Bad.tnx", no_run);
    assert!(!ok && log.contains("needs `fn run() -> Int64`"), "{log}");
    let stray = "class Main\n{\n    @Option(\"--x\", \"x\")\n    var x: Int64\n\n    fnc main() -> Int32 { return 0 }\n}\n";
    let (ok, log, _) = build(&dir.0, "Main.tnx", stray);
    assert!(!ok && log.contains("needs a @Command class"), "{log}");
}
