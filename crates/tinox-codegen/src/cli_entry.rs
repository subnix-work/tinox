//! `@Command` entry generation (#793): the `@tinox_main` of a CLI program.
//!
//! The first `@Command` class is the entry point; a program with `class Main` or another entry
//! keeps that one (`has_main`), and `@Command` programs are exempt from the `class Main`
//! requirement. The generated entry:
//!
//! 1. `--help`/`-h` prints the help text and `--version` the version, both with status 0, before
//!    anything else is validated;
//! 2. `tinox_cli_begin` checks argv against the declared options: an unknown option, an option
//!    without its value, a surplus positional or a malformed number is a usage error (`<cmd>: <reason>` and
//!    `Try '<cmd> --help'.` on stderr, status 2);
//! 3. the command object gets its field defaults, then every `@Option`/`@Argument` that was given
//!    (a missing required one is a usage error);
//! 4. `run()` is called and its `Int64` result is the process exit status.
//!
//! Supported field types (checked by annotation validation): `Bool` (flags), `String`, `Int64`
//! and `Int32`.
use super::{CliCommandInfo, CodeGen};
use std::fmt::Write;

/// `@Option` names split into the long (`--x`) and short (`-x`) spelling; either may be empty.
fn option_names(names: &[String]) -> (String, String) {
    let long = names.iter().find(|n| n.starts_with("--")).cloned().unwrap_or_default();
    let short = names.iter().find(|n| n.starts_with('-') && !n.starts_with("--")).cloned().unwrap_or_default();
    (long, short)
}

impl CodeGen {
    /// Emit `@tinox_main` for the first `@Command` class.
    pub(super) fn emit_cli_code(&mut self) {
        if self.cli_commands.is_empty() || self.has_main {
            return;
        }
        let cmd = self.cli_commands[0].clone();
        self.emit_cli_help(&cmd);
        self.emit_cli_main(&cmd);
        self.has_main = true;
    }

    /// `@__tinox_cli_help`: description, usage line, options and arguments, version.
    fn emit_cli_help(&mut self, cmd: &CliCommandInfo) {
        let mut entries: Vec<(String, String)> = cmd
            .options
            .iter()
            .map(|opt| {
                let (long, short) = option_names(&opt.names);
                let display = if short.is_empty() { long } else { format!("{short}, {long}") };
                (display, opt.description.clone())
            })
            .collect();
        entries.extend(cmd.arguments.iter().map(|arg| (format!("<{}>", arg.field_name), arg.description.clone())));

        writeln!(&mut self.lambda_ir, "define void @__tinox_cli_help() {{").unwrap();
        if !cmd.description.is_empty() {
            self.emit_cli_print(&cmd.description, true);
        }
        self.emit_cli_print("Usage: ", false);
        self.emit_cli_print(&cmd.cmd_name, false);
        self.emit_cli_print(" [options]\n", false);
        if !entries.is_empty() {
            self.emit_cli_print("Options:", true);
            for (names, desc) in &entries {
                let n = self.emit_lambda_string_literal(names);
                let d = self.emit_lambda_string_literal(desc);
                writeln!(&mut self.lambda_ir, "  call void @tinox_cli_print_option(i8* {n}, i8* {d})").unwrap();
            }
        }
        if let Some(version) = &cmd.version {
            self.emit_cli_print("Version: ", false);
            self.emit_cli_print(version, true);
        }
        writeln!(&mut self.lambda_ir, "  ret void\n}}\n").unwrap();
    }

    fn emit_cli_print(&mut self, text: &str, newline: bool) {
        let ptr = self.emit_lambda_string_literal(text);
        writeln!(&mut self.lambda_ir, "  call void @tinox_print_string(i8* {ptr})").unwrap();
        if newline {
            writeln!(&mut self.lambda_ir, "  call void @tinox_print_newline()").unwrap();
        }
    }

    /// Returns `has_flag(long, short) != 0` as an `i1` register.
    fn emit_cli_flag(&mut self, long: &str, short: &str) -> String {
        let l = self.emit_lambda_string_literal(long);
        let s = self.emit_lambda_string_literal(short);
        let raw = self.temp();
        let set = self.temp();
        writeln!(&mut self.lambda_ir, "  {raw} = call i64 @tinox_cli_has_flag(i8* {l}, i8* {s})").unwrap();
        writeln!(&mut self.lambda_ir, "  {set} = icmp ne i64 {raw}, 0").unwrap();
        set
    }

    fn emit_cli_main(&mut self, cmd: &CliCommandInfo) {
        let class = cmd.class_name.clone();
        writeln!(&mut self.lambda_ir, "define i64 @tinox_main() {{\nentry.tnx:").unwrap();

        let help = self.emit_cli_flag("--help", "-h");
        writeln!(&mut self.lambda_ir, "  br i1 {help}, label %show_help, label %check_version\nshow_help:").unwrap();
        writeln!(&mut self.lambda_ir, "  call void @__tinox_cli_help()\n  ret i64 0\ncheck_version:").unwrap();
        let version = self.emit_cli_flag("--version", "");
        writeln!(&mut self.lambda_ir, "  br i1 {version}, label %show_version, label %parse_args\nshow_version:").unwrap();
        self.emit_cli_print(cmd.version.as_deref().unwrap_or(""), true);
        writeln!(&mut self.lambda_ir, "  ret i64 0\nparse_args:").unwrap();

        // Validate argv against the declared options before touching the command object.
        let (mut values, mut flags) = (String::new(), String::from("--help\n-h\n--version\n"));
        for opt in &cmd.options {
            let list = if opt.field_type == "Bool" { &mut flags } else { &mut values };
            for name in &opt.names {
                list.push_str(name);
                list.push('\n');
            }
        }
        let name = self.emit_lambda_string_literal(&cmd.cmd_name);
        let values = self.emit_lambda_string_literal(&values);
        let flags = self.emit_lambda_string_literal(&flags);
        // Positions are 0-based; the highest declared one bounds how many may be given.
        let positionals = cmd.arguments.iter().map(|a| a.index + 1).max().unwrap_or(0);
        writeln!(&mut self.lambda_ir, "  call void @tinox_cli_begin(i8* {name}, i8* {values}, i8* {flags}, i64 {positionals})").unwrap();

        // The command object with its field defaults (a String field is "" unless declared).
        let layout = self.struct_layouts.get(&class).cloned().unwrap_or_default();
        let byte_size = (layout.len() * 8).max(8);
        writeln!(&mut self.lambda_ir, "  %cmd_raw = call i8* @tinox_alloc(i64 {byte_size})").unwrap();
        writeln!(&mut self.lambda_ir, "  %cmd_obj = bitcast i8* %cmd_raw to i64*").unwrap();
        self.emit_field_defaults(&class, "%cmd_obj");

        for opt in &cmd.options {
            let Some(idx) = layout.iter().position(|f| f == &opt.field_name) else { continue };
            let (long, short) = option_names(&opt.names);
            let slot = self.emit_cli_slot(idx);
            if opt.field_type == "Bool" {
                let set = self.emit_cli_flag(&long, &short);
                let wide = self.temp();
                writeln!(&mut self.lambda_ir, "  {wide} = zext i1 {set} to i64").unwrap();
                writeln!(&mut self.lambda_ir, "  store i64 {wide}, i64* {slot}").unwrap();
                continue;
            }
            let l = self.emit_lambda_string_literal(&long);
            let s = self.emit_lambda_string_literal(&short);
            let required = opt.required as i64;
            if opt.field_type == "String" {
                let text = self.temp();
                writeln!(&mut self.lambda_ir, "  {text} = call i8* @tinox_cli_option_value(i8* {l}, i8* {s}, i64 {required})").unwrap();
                self.emit_cli_store_string(&text, &slot);
            } else {
                let current = self.emit_cli_load_int(&opt.field_type, &slot);
                let value = self.temp();
                writeln!(&mut self.lambda_ir, "  {value} = call i64 @tinox_cli_option_int(i8* {l}, i8* {s}, i64 {required}, i64 {current}, i64 {})", (opt.field_type == "Int32") as i64).unwrap();
                self.emit_cli_store_int(&opt.field_type, &value, &slot);
            }
        }

        for arg in &cmd.arguments {
            let Some(idx) = layout.iter().position(|f| f == &arg.field_name) else { continue };
            let slot = self.emit_cli_slot(idx);
            let name = self.emit_lambda_string_literal(&arg.field_name);
            let required = arg.required as i64;
            if arg.field_type == "String" {
                let text = self.temp();
                writeln!(&mut self.lambda_ir, "  {text} = call i8* @tinox_cli_positional_value(i32 {}, i64 {required}, i8* {name})", arg.index).unwrap();
                self.emit_cli_store_string(&text, &slot);
            } else {
                let current = self.emit_cli_load_int(&arg.field_type, &slot);
                let value = self.temp();
                writeln!(&mut self.lambda_ir, "  {value} = call i64 @tinox_cli_positional_int(i32 {}, i64 {required}, i8* {name}, i64 {current}, i64 {})", arg.index, (arg.field_type == "Int32") as i64).unwrap();
                self.emit_cli_store_int(&arg.field_type, &value, &slot);
            }
        }

        writeln!(&mut self.lambda_ir, "  %cli_ret = call i64 @{class}_run(i64* %cmd_obj)\n  ret i64 %cli_ret\n}}\n").unwrap();
    }

    fn emit_cli_slot(&mut self, idx: usize) -> String {
        let slot = self.temp();
        writeln!(&mut self.lambda_ir, "  {slot} = getelementptr i64, i64* %cmd_obj, i64 {idx}").unwrap();
        slot
    }

    /// Stores a parsed String unless it is null (option absent: the default stays).
    fn emit_cli_store_string(&mut self, text: &str, slot: &str) {
        let (absent, bits, set, done) = (self.temp(), self.temp(), self.new_bb("cli_set"), self.new_bb("cli_done"));
        writeln!(&mut self.lambda_ir, "  {absent} = icmp eq i8* {text}, null").unwrap();
        writeln!(&mut self.lambda_ir, "  br i1 {absent}, label %{done}, label %{set}\n{set}:").unwrap();
        writeln!(&mut self.lambda_ir, "  {bits} = ptrtoint i8* {text} to i64").unwrap();
        writeln!(&mut self.lambda_ir, "  store i64 {bits}, i64* {slot}\n  br label %{done}\n{done}:").unwrap();
    }

    /// The field's current value as i64 (an Int32 default is stored as i32).
    fn emit_cli_load_int(&mut self, field_type: &str, slot: &str) -> String {
        let value = self.temp();
        if field_type == "Int32" {
            let (narrow, raw) = (self.temp(), self.temp());
            writeln!(&mut self.lambda_ir, "  {narrow} = bitcast i64* {slot} to i32*").unwrap();
            writeln!(&mut self.lambda_ir, "  {raw} = load i32, i32* {narrow}").unwrap();
            writeln!(&mut self.lambda_ir, "  {value} = sext i32 {raw} to i64").unwrap();
        } else {
            writeln!(&mut self.lambda_ir, "  {value} = load i64, i64* {slot}").unwrap();
        }
        value
    }

    /// Stores an i64 into an Int64 slot, or narrows it for Int32 (range-checked by the runtime).
    fn emit_cli_store_int(&mut self, field_type: &str, value: &str, slot: &str) {
        if field_type == "Int32" {
            let (narrow, ptr) = (self.temp(), self.temp());
            writeln!(&mut self.lambda_ir, "  {narrow} = trunc i64 {value} to i32").unwrap();
            writeln!(&mut self.lambda_ir, "  store i64 0, i64* {slot}").unwrap();
            writeln!(&mut self.lambda_ir, "  {ptr} = bitcast i64* {slot} to i32*").unwrap();
            writeln!(&mut self.lambda_ir, "  store i32 {narrow}, i32* {ptr}").unwrap();
        } else {
            writeln!(&mut self.lambda_ir, "  store i64 {value}, i64* {slot}").unwrap();
        }
    }
}
