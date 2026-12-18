//! Test runner emission (#794): the `@tinox_main` of a `tinox test` executable.
//!
//! One executable is compiled per test file and serves all of its tests. Each run selects one
//! test with `TEST_INDEX_FLAG <index>` (the index into the `TestEntry` list given to
//! `CodeGen::set_test_entries`), so every test gets a fresh process: mutable statics, native
//! globals and startup state do not leak between tests. The exit status is the result:
//! `TEST_EXIT_PASSED`, `TEST_EXIT_FAILED` (false, a throw, or a failing hook), or
//! `TEST_EXIT_INVALID_INDEX`. A panic such as a failed `assert` exits through the runtime with
//! its own message, which carries the source location.
//!
//! Discovery, selection, execution and reporting live in the compiler (`crates/tinox/src/
//! test_runner.rs`); ordinary entry generation (`class Main`, the bootstrap) stays out of here.
use super::CodeGen;
use std::fmt::Write;

/// Command-line flag that selects the test to run.
pub const TEST_INDEX_FLAG: &str = "--tinox-test-index";
pub const TEST_EXIT_PASSED: i32 = 0;
pub const TEST_EXIT_FAILED: i32 = 1;
pub const TEST_EXIT_INVALID_INDEX: i32 = 2;

/// Literal argument of a parameterized `@Case` (#547).
#[derive(Debug, Clone)]
pub enum TestArg {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
}

/// One executable test: the method, its `@Case` arguments and the class's
/// `@BeforeEach` / `@AfterEach` methods, in declaration order.
#[derive(Debug, Clone)]
pub struct TestEntry {
    pub class: String,
    pub method: String,
    pub args: Vec<TestArg>,
    pub before: Vec<String>,
    pub after: Vec<String>,
}

impl CodeGen {
    pub fn set_test_entries(&mut self, entries: Vec<TestEntry>) {
        self.test_entries = entries;
    }

    /// True once test entries are set: then `emit_test_code` defines `@tinox_main`, and the
    /// ordinary bootstrap must not (an imported controller's routes would otherwise turn the test
    /// executable into the running service).
    pub(super) fn is_test_build(&self) -> bool {
        !self.test_entries.is_empty()
    }

    /// Dispatch one selected test per process, sharing compilation across the file.
    pub(super) fn emit_test_code(&mut self) {
        if self.test_entries.is_empty() || self.has_main {
            return;
        }
        let selector = self.make_string_const(TEST_INDEX_FLAG);
        let mut b = String::new();
        writeln!(&mut b, "define i64 @tinox_main() {{").unwrap();
        writeln!(&mut b, "  %index_slot = alloca i64").unwrap();
        writeln!(&mut b, "  %argument = call i8* @tinox_cli_get_string(i8* {selector}, i8* null)").unwrap();
        writeln!(&mut b, "  %parsed = call i32 @tinox_parse_int_checked(i8* %argument, i64* %index_slot)").unwrap();
        writeln!(&mut b, "  %valid = icmp ne i32 %parsed, 0").unwrap();
        writeln!(&mut b, "  br i1 %valid, label %dispatch, label %invalid").unwrap();
        writeln!(&mut b, "dispatch:").unwrap();
        writeln!(&mut b, "  %index = load i64, i64* %index_slot").unwrap();
        writeln!(&mut b, "  switch i64 %index, label %invalid [").unwrap();
        for index in 0..self.test_entries.len() {
            writeln!(&mut b, "    i64 {index}, label %test{index}").unwrap();
        }
        writeln!(&mut b, "  ]").unwrap();
        writeln!(&mut b, "invalid:").unwrap();
        writeln!(&mut b, "  ret i64 {TEST_EXIT_INVALID_INDEX}").unwrap();
        let entries = self.test_entries.clone();
        for (index, entry) in entries.iter().enumerate() {
            let (class, method) = (&entry.class, &entry.method);
            let n_fields = self.struct_layouts.get(class).map_or(0, Vec::len);
            let byte_size = (n_fields * 8).max(8);
            writeln!(&mut b, "test{index}:").unwrap();
            writeln!(&mut b, "  %raw{index} = call i8* @tinox_alloc(i64 {byte_size})").unwrap();
            writeln!(&mut b, "  %obj{index} = bitcast i8* %raw{index} to i64*").unwrap();
            for fi in 0..n_fields {
                writeln!(&mut b, "  %zi{index}_{fi} = getelementptr i64, i64* %obj{index}, i64 {fi}").unwrap();
                writeln!(&mut b, "  store i64 0, i64* %zi{index}_{fi}").unwrap();
            }
            writeln!(&mut b, "  %code{index} = alloca i64").unwrap();
            writeln!(&mut b, "  store i64 1, i64* %code{index}").unwrap();
            // Setup: a throwing @BeforeEach skips the test body but not teardown.
            for (h, hook) in entry.before.iter().enumerate() {
                writeln!(&mut b, "  call void @{class}_{hook}(i64* %obj{index})").unwrap();
                writeln!(&mut b, "  %be{index}_{h} = load i64, i64* @__tinox_err").unwrap();
                writeln!(&mut b, "  %bad{index}_{h} = icmp ne i64 %be{index}_{h}, 0").unwrap();
                writeln!(&mut b, "  br i1 %bad{index}_{h}, label %after{index}, label %next{index}_{h}").unwrap();
                writeln!(&mut b, "next{index}_{h}:").unwrap();
            }
            let mut call_args = format!("i64* %obj{index}");
            for arg in &entry.args {
                match arg {
                    TestArg::Int(v) => call_args.push_str(&format!(", i64 {v}")),
                    TestArg::Float(v) => call_args.push_str(&format!(", double {:e}", v)),
                    TestArg::Bool(v) => call_args.push_str(&format!(", i1 {}", if *v { 1 } else { 0 })),
                    TestArg::Str(v) => {
                        let c = self.make_string_const(v);
                        call_args.push_str(&format!(", i8* {c}"));
                    }
                }
            }
            // @Test returns Bool (i1); widening its call ABI would read garbage.
            writeln!(&mut b, "  %result{index} = call i1 @{class}_{method}({call_args})").unwrap();
            writeln!(&mut b, "  %rcode{index} = select i1 %result{index}, i64 0, i64 1").unwrap();
            writeln!(&mut b, "  store i64 %rcode{index}, i64* %code{index}").unwrap();
            writeln!(&mut b, "  br label %after{index}").unwrap();
            // Teardown always runs; the test's pending error is parked so the hook's own
            // post-call error checks do not return early, then restored.
            writeln!(&mut b, "after{index}:").unwrap();
            writeln!(&mut b, "  %saved{index} = load i64, i64* @__tinox_err").unwrap();
            writeln!(&mut b, "  store i64 0, i64* @__tinox_err").unwrap();
            writeln!(&mut b, "  %hookfail{index} = alloca i64").unwrap();
            writeln!(&mut b, "  store i64 0, i64* %hookfail{index}").unwrap();
            for (h, hook) in entry.after.iter().enumerate() {
                writeln!(&mut b, "  call void @{class}_{hook}(i64* %obj{index})").unwrap();
                writeln!(&mut b, "  %ae{index}_{h} = load i64, i64* @__tinox_err").unwrap();
                writeln!(&mut b, "  %af{index}_{h} = icmp ne i64 %ae{index}_{h}, 0").unwrap();
                writeln!(&mut b, "  %av{index}_{h} = zext i1 %af{index}_{h} to i64").unwrap();
                writeln!(&mut b, "  %ao{index}_{h} = load i64, i64* %hookfail{index}").unwrap();
                writeln!(&mut b, "  %an{index}_{h} = or i64 %ao{index}_{h}, %av{index}_{h}").unwrap();
                writeln!(&mut b, "  store i64 %an{index}_{h}, i64* %hookfail{index}").unwrap();
                writeln!(&mut b, "  store i64 0, i64* @__tinox_err").unwrap();
            }
            writeln!(&mut b, "  %sf{index} = icmp ne i64 %saved{index}, 0").unwrap();
            writeln!(&mut b, "  %sv{index} = zext i1 %sf{index} to i64").unwrap();
            writeln!(&mut b, "  %hf{index} = load i64, i64* %hookfail{index}").unwrap();
            writeln!(&mut b, "  %cd{index} = load i64, i64* %code{index}").unwrap();
            writeln!(&mut b, "  %m1{index} = or i64 %sv{index}, %hf{index}").unwrap();
            writeln!(&mut b, "  %m2{index} = or i64 %m1{index}, %cd{index}").unwrap();
            writeln!(&mut b, "  %fail{index} = icmp ne i64 %m2{index}, 0").unwrap();
            writeln!(&mut b, "  %final{index} = select i1 %fail{index}, i64 1, i64 0").unwrap();
            writeln!(&mut b, "  ret i64 %final{index}").unwrap();
        }
        writeln!(&mut b, "}}\n").unwrap();
        self.lambda_ir.push_str(&b);
        self.has_main = true;
    }
}
