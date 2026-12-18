//! Check the integer contract at the CLI boundary in both native build modes.
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);
const TYPES: [(&str, u32, bool); 8] = [
    ("Int8", 8, true),
    ("Int16", 16, true),
    ("Int32", 32, true),
    ("Int64", 64, true),
    ("UInt8", 8, false),
    ("UInt16", 16, false),
    ("UInt32", 32, false),
    ("UInt64", 64, false),
];

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "tinox-shift-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn program(&self, body: &str) {
        fs::write(
            self.0.join("Main.tnx"),
            format!("class Main {{ fnc main() -> Int32 {{\n{body}\nreturn 0\n}} }}\n"),
        )
        .unwrap();
    }

    fn tinox(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_tinox"))
            .args(args)
            .current_dir(&self.0)
            .env("TINOX_FRONTEND_CACHE_DIR", self.0.join("cache"))
            .output()
            .unwrap()
    }

    fn run(&self, mode: &[&str]) -> Output {
        let build = self.tinox(&[&["build", "Main.tnx", "-o", "app"], mode].concat());
        assert!(
            build.status.success(),
            "{}",
            String::from_utf8_lossy(&build.stderr)
        );
        Command::new(self.0.join("app"))
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn invalid_literal_counts_are_type_errors_at_the_operand() {
    let project = Project::new();
    for (ty, bits, _) in TYPES {
        for count in ["-1".into(), bits.to_string(), "18446744073709551615".into()] {
            let line = format!("println(x << {count})");
            project.program(&format!("const x: {ty} = 1\n{line}"));
            for verb in ["check", "build"] {
                let output = project.tinox(if verb == "check" {
                    &["check", "Main.tnx"]
                } else {
                    &["build", "Main.tnx", "-o", "app"]
                });
                let message = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(!output.status.success(), "{ty} {verb}: {message}");
                assert!(message.contains("Main.tnx:3:14:"), "{ty} {verb}: {message}");
                assert!(
                    message.contains(&format!(
                        "shift count {count} is out of range for a {bits}-bit value"
                    )),
                    "{ty} {verb}: {message}"
                );
                assert!(!project.0.join("app").exists());
            }
        }
    }

    project.program("println(1.0 << 1)\nprintln(1 >> 1.0)");
    let output = project.tinox(&["check", "Main.tnx"]);
    assert!(!output.status.success());
}

fn fixed_width(value: i128, bits: u32, signed: bool) -> i128 {
    let modulus = 1_i128 << bits;
    let residue = value.rem_euclid(modulus);
    if signed && residue >= modulus / 2 {
        residue - modulus
    } else {
        residue
    }
}

#[test]
fn shifts_and_mixed_arithmetic_match_integer_model() {
    let project = Project::new();
    let mut body = String::new();
    let mut expected = String::new();
    for (index, (ty, bits, signed)) in TYPES.into_iter().enumerate() {
        let modulus = 1_i128 << bits;
        let x = if signed { -3 } else { modulus - 3 };
        writeln!(body, "const x{index}: {ty} = {x}").unwrap();
        for count in [0, bits - 1] {
            let raw = x.rem_euclid(modulus);
            let sign_extended = fixed_width(raw, bits, true);
            for (op_index, (operator, outcome)) in [
                ("<<", (raw << count).rem_euclid(modulus)),
                (">>", raw >> count),
                (">>>", sign_extended >> count),
            ]
            .into_iter()
            .enumerate()
            {
                let name = format!("s{index}_{count}_{op_index}");
                writeln!(body, "const {name}: {ty} = x{index} {operator} {count}").unwrap();
                writeln!(body, "println({name})").unwrap();
                writeln!(expected, "{}", fixed_width(outcome, bits, signed)).unwrap();
            }
        }
        // A runtime Int64 count must not widen the left operand.
        writeln!(
            body,
            "const dynamic{index}: Int64 = \"1\".toInt()\nprintln(x{index} << dynamic{index})"
        )
        .unwrap();
        writeln!(expected, "{}", fixed_width(x * 2, bits, signed)).unwrap();
    }
    body.push_str(
        "const a: Int8 = -7\nconst b: UInt16 = 60000\nconst c: UInt64 = 18446744073709551615\n",
    );
    body.push_str("println(a + b)\nprintln(a < b)\nprintln(c + a)\nprintln(c > a)\n");
    writeln!(
        expected,
        "{}\n{}\n{}\n{}",
        -7 + 60000,
        -7 < 60000,
        fixed_width(i128::from(u64::MAX) - 7, 64, false),
        i128::from(u64::MAX) > fixed_width(-7, 64, false)
    )
    .unwrap();

    // A byte literal is typed as Int64 even when initially emitted as i8.
    body.push_str("println(b'A' << 8)\n");
    writeln!(expected, "{}", i64::from(b'A') * 256).unwrap();

    project.program(&body);
    for mode in [&[][..], &["--debug"][..]] {
        let output = project.run(mode);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
    }
}

#[test]
fn dynamic_counts_are_checked_before_narrowing() {
    let project = Project::new();
    for (declaration, count) in [
        ("const n: Int64 = \"-1\".toInt()", "-1"),
        ("const n: UInt8 = 255", "255"),
        (
            "const n: UInt64 = 18446744073709551615",
            "18446744073709551615",
        ),
        ("const n: Int64 = \"256\".toInt()", "256"),
    ] {
        project.program(&format!(
            "const x: Int8 = 3\n{declaration}\nprintln(x << n)"
        ));
        for mode in [&[][..], &["--debug"][..]] {
            let output = project.run(mode);
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(output.stdout.is_empty(), "{output:?}");
            let diagnostic =
                format!("runtime error: shift count {count} out of range for a 8-bit value");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains(&diagnostic),
                "{output:?}"
            );
        }
    }
}
