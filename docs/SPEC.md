# Tinox Programming Language Specification

**Compiler release:** 2.9.11

**Verification scope** — The reference links executable fixtures where
available. `make docs-check` checks this release against the compiler, parses
the Tinox snippets and builds and runs the two entry paths described below.
Other examples can contain illustrative names. Parsing alone establishes
neither type correctness nor full language conformance.

---

## Overview

Tinox is a statically typed, compiled programming language combining
Java-like class-based syntax with Go-inspired concurrency (`spawn`/`await`)
and a **declarative, annotation-driven design** for boilerplate-heavy
concerns: REST routing, WebSocket/AMQP endpoints, dependency injection,
JSON (de)serialization, and CLI argument parsing all work by attaching
`@Annotation`s to classes/methods/parameters rather than hand-writing
wiring code — see [Annotations](#annotations) below. Programs compile
through a hand-emitted LLVM IR backend to native executables, linked
against a C runtime (`runtime/runtime.c`) that provides automatic
garbage collection, real POSIX-thread concurrency, and the HTTP/WebSocket/
AMQP/TLS primitives the stdlib annotations build on.

### Supported targets

The compiler builds native Linux executables on x86-64 (`x86_64`) and ARM64
(`aarch64`). `TINOX_TARGET` defaults to the host. An unknown target or a
different architecture fails before linking. See [target selection](../crates/tinox-codegen/src/target.rs)
and the [native and negative tests](../crates/tinox/tests/target_selection.rs).

On both glibc targets debug and release builds default to the conservative,
non-moving Tinox collector. `TINOX_GC=boehm` selects Boehm. Sanitizer builds
using `-DTINOX_NO_GC` disable collection and reject an explicit
`TINOX_GC=tinox`. The [ARM64 coverage matrix](arm64.md) describes the
platform-specific stack and register handling and the limits of native CI.

## Lexical Structure

### Identifiers

Identifiers start with a letter or underscore, followed by any number of
letters, digits, or underscores.

```
identifier ::= (letter | '_') (letter | digit | '_')*
```

### Keywords

```
if          else        while       for         loop        return
break       continue    match       case        class       interface
extends     implements  trait       enum        new         this
super       self        public      private     protected   package
static      final       abstract    override    readonly    var
val         let         const       mut         fn          fnc
throw       throws      try         catch       finally     defer
spawn       channel     send        recv        select      default
async       await       module      namespace   import      export
as          in          where       extern      unsafe      ref
sizeof      typeof      is          cast        null        Nothing
Never       Any         true        false       immutable
```

Some keywords remain reserved without a working implementation — see
[Trait Declarations](#trait-declarations) (`trait`). The `channel`/`send`/`recv`
primitives are implemented; see [Concurrency](#concurrency) for their boundaries.
`case` is reserved but `match` arms do not currently use it (see
[Match Expressions](#match-expressions)).

### Literals

#### Integer Literals
```
int-literal ::= decimal | hex | octal | binary
decimal     ::= digit+
hex         ::= '0' ('x' | 'X') hexdigit+
octal       ::= '0' ('o' | 'O') octdigit+
binary      ::= '0' ('b' | 'B') bindigit+
```

#### Float Literals
```
float-literal ::= digit+ '.' digit+ exponent?
exponent      ::= ('e' | 'E') ('+' | '-')? digit+
```

A float literal needs digits on both sides of the dot (`5.0`, not `5.`, which
starts a member access) and always contains a dot (`1.0e3`, not `1e3`).

#### String Literals
```
string-literal ::= '"' (escaped | character)* '"'
escaped        ::= '\' (n | t | r | \ | " | ' | x hexdigit hexdigit | u '{' hexdigit+ '}' | U hexdigit{8})
```

#### Character Literals
```
char-literal ::= '\'' (escaped | character) '\''
```

#### Boolean Literals
```
true | false
```

### Operators

```
+    -    *    /    %    =    ==   !=   <    >    <=   >=
&&   ||   !    &    |    ^    ~    <<   >>   >>>  ++   --
+=   -=   *=   /=   %=   &=   |=   ^=   <<=  >>=  >>>=
->   =>   ::   ..   ...  ?    ??   ?:   @    ,    .
```

### Whitespace and Comments

- Whitespace (spaces, tabs, carriage returns) is ignored except to separate
  tokens.
- Newlines end statements (see [Statement Termination](#statement-termination)).
- Single-line comments start with `//`.
- Multi-line comments start with `/*` and end with `*/`. The stdlib
  (`crates/tinox-core/**/*.tnx`) uses `/** ... */` as a doc-comment
  convention, but this is stylistic — the lexer treats it as an ordinary
  block comment, not a distinct doc-comment token.

### Statement Termination

A statement ends at the end of its line. There is no statement terminator
character: a `;` that terminates a statement is a hard compile error ("semicolons
were removed"), and several statements cannot share a line.

A statement **continues** on the next line only when

- the line ends with a binary operator, a comma or an opening bracket
  (`(` `[` `{`), or
- the next line starts with `.` (a method chain).

Inside `( )` and `[ ]` newlines are ordinary whitespace. Anything else ends the
statement. In particular a line that starts with `(`, `[`, `-` or `+` directly
after a complete expression is a hard error (the compiler never guesses whether it
continues the previous line or begins a new statement); put the operator at the end
of the previous line, or restructure the code.

```tinox
const total = first +
    second +
    third                  // continues: lines end with an operator

const name = user
    .profile()
    .displayName()         // continues: lines start with '.'

return                     // a bare 'return' ends at its line; the value must
    value                  // start on the same line (this is a separate statement)
```

Specifics:

- `else`, `catch` and `finally` may start a line after the closing `}`.
- The last statement before a closing `}` needs no line break
  (`fn f() -> Int64 { return 1 }`).
- A function signature that is not followed by `{` is an abstract declaration and
  ends at its line (interface and trait methods).
- Enum variants are separated by newlines, one variant per line
  (`enum E { A B }` and `enum E { A, B }` are errors).
- Match arms are separated by a newline or a comma.
- The one remaining `;` is the separator inside a C-style `for (init; cond; update)`
  header, which is not a statement terminator.

### Brace Style

**Allman style is the enforced convention** (`tinox fmt`'s only supported
output style, see [Tooling](#tooling)): the opening brace of a class,
method, `if`, `while`, etc. goes on its own line, not at the end of the
previous line:

```tinox
class Point
{
    var x: Float64
    var y: Float64

    fn distanceTo(other: Point) -> Float64
    {
        if (this.x == other.x)
        {
            return 0.0
        }
        return 1.0
    }
}
```

Every example in this document follows this style, matching the entire
codebase.

---

## Type System

### Primitive Types

| Type      | Description                       | Size    |
|-----------|------------------------------------|---------|
| Int8      | 8-bit signed integer               | 1 byte  |
| Int16     | 16-bit signed integer              | 2 bytes |
| Int32     | 32-bit signed integer              | 4 bytes |
| Int64     | 64-bit signed integer              | 8 bytes |
| UInt8     | 8-bit unsigned integer             | 1 byte  |
| UInt16    | 16-bit unsigned integer            | 2 bytes |
| UInt32    | 32-bit unsigned integer            | 4 bytes |
| UInt64    | 64-bit unsigned integer            | 8 bytes |
| Float32   | 32-bit IEEE 754 float              | 4 bytes |
| Float64   | 64-bit IEEE 754 float              | 8 bytes |
| Bool      | Boolean (true/false)               | 1 byte  |
| Char      | Unicode scalar value (i32-backed)  | 4 bytes |
| String    | UTF-8 encoded string                | varies  |
| Nothing   | No value (like `void`)              | 0 bytes |
| Never     | Diverging type (a function that never returns) | 0 bytes |
| Any       | Dynamic/root type                   | varies  |

There is **no `Unit` type** — `Nothing` is the "no return value" type
used throughout the codebase (e.g. `fn removeTaskAt(...) -> Nothing`).
`Never`/`Any` exist in the type system and are handled by the type
checker/codegen, but have essentially no real usage in example/stdlib code
today — treat them as available but rarely-exercised.

### Composite Types

```
Array<T>            Built-in array type
List<T>              Growable list (stdlib class, tinox.core.list — the
                      one actually used pervasively for collections)
Map<K, V>            Built-in map type
Ref<T>               Mutable reference to T
(T1, T2, ...)        Tuple type, indexed with .0/.1/...
T?                    Nullable type (parsed and type-checked; new library
                      lookup APIs use Option<T> for absence; legacy APIs
                      may still return sentinels)
fnc(P1, P2) -> R      Function type (e.g. `const g: fnc(Int64) -> Int64 = x => x * 3`)
```

`List<T>` (not `Array<T>`) is what almost all real code reaches for — see
`.push()`/`.pop()`/`.len()` usage throughout the stdlib and examples.

---

## Declarations

### Variable Declarations

```tinox
// Immutable variable (`let` is still accepted as a deprecated alias for `const`)
const x: Int32 = 42
const y: Int64 = 100

// Mutable variable
var counter: Int32 = 0
counter = counter + 1
```

### Modules, Namespaces, and Imports

Every stdlib file declares a dotted-path module and matching namespace
block up front:

```tinox
module tinox.core.result

namespace tinox.core.result
{
    class Result<T>
    {
        // ...
    }
}
```

Project-local files (examples, application code) typically skip the
`module`/`namespace` wrapper entirely and declare types at the top level
of the file — both forms are valid, and imports work identically either
way:

```tinox
import tinox.core.http_server   // pull in a stdlib module
import tinox.core.json
import User                      // pull in a project-local type
```

**Since 2026-07-26, every `.tnx` file may contain at most one top-level
`class`/`interface`/`enum`.** If it declares one, the file name must match
the type name exactly (`class Player` → `Player.tnx`). Files with no type
at all (plain `fn`/`main` scripts) are unaffected. A directory can hold
multiple such single-type files under one importable module path — one
`import` statement pulls in every file in the directory. Files with no
type (driver/entry-point scripts) keep whatever name they had.

### Static Methods (`fnc`)

Static methods belong to a class but do not require an object instance.
They are declared with `fnc` and called via `ClassName::method(args)`.

`::` is mandatory here, not a stylistic choice: `ClassName.method(args)`
is a compile error that names the correct form. `.` is reserved for calls
through a value (an instance method, or a builtin on a String/List/Map).
Both spellings used to compile identically and silently, which let the two
drift apart inside a single file — `Json::serialize` next to `DB.of`.

```tinox
class Utils
{
    fnc add(a: Int64, b: Int64) -> Int64
    {
        return a + b
    }

    fnc square(x: Int64) -> Int64
    {
        return x * x
    }
}

Utils::add(3, 4)     // 7
Utils::square(5)     // 25
```

### Instance Methods (`fn`)

Instance methods have access to `this` and are called on an object.

```tinox
class Point
{
    var x: Float64
    var y: Float64

    fn distanceTo(other: Point) -> Float64
    {
        const dx: Float64 = this.x - other.x
        const dy: Float64 = this.y - other.y
        return (dx * dx + dy * dy).sqrt()
    }
}
```

### Object Construction

Objects are built with **struct-literal syntax** — field name/value pairs
in braces, not a positional `new ClassName(args)` constructor call:

```tinox
const p: Point = Point { x: 1.0, y: 2.0 }
const user: User = User { id: 1, name: "Alice" }
```

### Entry Point (`class Main`)

For an ordinary executable, put `class Main` and its static
`fnc main() -> Int32` in `Main.tnx`. The following program prints `Hello!`
and exits with status zero. Free functions cannot supply the entry point.

```tinox
class Main
{
    fnc main() -> Int32
    {
        println("Hello!")
        return 0
    }
}
```

An [auto-run component](#auto-run-annotations--auto-run-programs) such as
an annotated REST controller still needs the application entry. Import the
controller from `Main.tnx`. See [the REST example](../examples/rest_auto/Main.tnx).
A well-typed library class alone passes `tinox check`, but building it as an
executable without an entry produces `TINOX-ENTRY`.

An `@Command` CLI has its own generated argument dispatcher. For example,
run these commands from the repository root with [GreetCommand.tnx](../examples/GreetCommand.tnx).

```sh
tinox build examples/GreetCommand.tnx -o greet
./greet --name Tinox
```

The command prints `Hello, Tinox!` without a `Main` class. Separately,
`tinox test` generates its own test runner.

Rules of the generated dispatcher:

- `@Option("--long,-s", "description"[, required])` and `@Argument(position, "description"[,
  required])` bind fields of type `Bool` (options only, as flags), `String`, `Int64` or `Int32`.
  Any other type is a compile error. So is a `@Command` class without `fn run() -> Int64`, whose
  result becomes the exit status.
- `--help`/`-h` and `--version` print and exit with status 0 before anything else is checked.
- Fields keep their declared defaults when an option or argument is absent. A `String` field
  without a default is `""`.
- Each of the following prints `<cmd>: <reason>` and `Try '<cmd> --help'.` on stderr and exits
  with status 2. `run()` is not called.
  - an unknown option;
  - an option without its value;
  - a surplus positional;
  - a value that is not an integer, or out of range for `Int32`;
  - a missing required option or argument.
- Only value-taking options consume the next token. A token such as `-5` is a value, not an
  option. When an option is repeated, the last occurrence wins.

### Class Declarations

```tinox
class Circle
{
    var radius: Float64

    fn area() -> Float64
    {
        return 3.14159 * this.radius * this.radius
    }

    fnc unitCircle() -> Circle
    {
        return Circle { radius: 1.0 }
    }
}
```

### Class Inheritance

```tinox
class Animal
{
    var name: String

    fn speak() -> String
    {
        return "..."
    }
}

class Dog extends Animal
{
    fn speak() -> String
    {
        return "Woof!"
    }
}
```

### Interface Declarations

Interface methods are signature-only (no body, the declaration ends at its line) —
there is no support for default method implementations in interfaces
today.

```tinox
interface IDrawable
{
    fn draw() -> Int64
}

class CheckerImpl implements IChecker
{
    fn draw() -> Int64
    {
        return 0
    }
}
```

### Enum Declarations

Variants may carry associated data. Variants are separated by newlines (one
variant per line).

```tinox
enum Direction
{
    North
    South
    East
    West
    Diagonal(dx: Int32, dy: Int32)
}
```

Variant values are referenced either as `EnumName::Variant` or
`EnumName.Variant` — both forms occur in real code.

An enum whose variants all carry no data also has a name and text conversion
built in:

```tinox
enum TaskStatus
{
    QUEUED
    RUNNING
    DONE
}

const s = TaskStatus::parse("RUNNING")   // text -> variant; fails hard on an unknown name
println(s.name)                          // "RUNNING"
const all = TaskStatus::values()         // List<TaskStatus>, in declaration order
```

`value.name` fails hard for a value that is not one of the variants. A variant
that is itself called `parse` or `values` keeps its meaning as a variant. Enums
whose name is declared more than once (two modules) get none of these.
Behind the scenes the compiler synthesizes a hidden `__Enum_<Name>` class.

In an `@Entity`, a field of such an enum type is a text column holding the
variant name (`where` filters compare against the name too):

```tinox
@Entity
@Table("tasks")
class Job
{
    @Id @GeneratedValue
    var id: Int64
    var status: TaskStatus
}
// DB::of(Job).filter(j => j.status == TaskStatus::DONE).count()
```

An unknown name in the column fails hard when the row is read. A `first()`
that finds no row leaves the enum field at 0, which matches no variant.

### Trait Declarations

`trait` is a reserved keyword recognized by the lexer/parser, but has
**zero real usage** anywhere in the current codebase (stdlib, examples,
or tests) — treat it as not yet a working feature rather than something
to reach for.

### Match Expressions

```tinox
match v
{
    Str(s) => return s.len()
    _      => return 0
}
```

Arms are separated by a newline (a `,` is also accepted), use `=>` (not `case`), and `_` is
the wildcard pattern. Arm bodies can also be blocks:

```tinox
match tf[5]
{
    BoolVal(b) => { more1 = b }
    _          => {}
}
```

### Generics

```tinox
class Pair<T, U>
{
    var first: T
    var second: U

    fn new(first: T, second: U) -> Pair<T, U>
    {
        return Pair<T, U> { first: first, second: second }
    }
}
```

A method can introduce its own type parameter independent of its class's:

```tinox
class Box<T>
{
    var value: T

    fn transform<U>(f: fnc(T) -> U) -> Box<U>
    {
        return Box<U> { value: f(this.value) }
    }
}
```

Generic bound syntax (`<T: SomeInterface>` / `where T: X`) is not
exercised anywhere in real code today.

### Absence and recoverable errors

New library contracts use the existing `tinox.core.option.Option<T>` for
an absent value and `tinox.core.result.Result<T>` for an expected failure.
`Some("")` is a present empty string; `None` is absence. An empty value is
not evidence of failure. Use `isSome()`/`isNone()` or `unwrapOr()` to handle
absence deliberately. Do not add a nullable `T?` variant of the same lookup
or mix nullable and optional values without distinct domain meanings.

`Result<T>` has a **String** error today. Check `isOk()`/`isErr()`, then
read the value or `getError()`. Never infer success from an empty error or
parse error wording as a machine-readable code. Preserve operation, target,
and underlying cause in failure messages; redact secrets. An API that needs
stable error codes or retry metadata should define a domain outcome object
with documented fields. This increment does not introduce `Result<T,E>`,
change generic arity, or change the List-backed representation. Typed errors
and representation changes require separate design and allocation evidence.
`Result<Option<T>>` is appropriate only when an operation can independently
fail or succeed without a value.

Exceptions (`throw String`, `catch e: String`) propagate to the caller's
handler and remain appropriate for violated preconditions, programming or
setup failures, and existing throwing contracts. `Option.unwrap()` on None
throws `"Option is None"`; `Result.unwrap()` on Err throws its original
error string. They are explicit conversions to an exception contract.
`map`/`andThen` callbacks can throw; neither container catches callback
exceptions. Use `finally` for required cleanup on normal or exceptional
exit; returning an Err is ordinary control flow and still requires cleanup.
Process aborts and runtime safety checks are not recoverable Result errors.

The first additive migration is `HttpRequest.findHeader`, `findParam`,
`findQuery`, and `QueryString::find`, all returning `Option<String>`.
Headers retain case-insensitive lookup with exact spelling preferred;
path/query names are case-sensitive. Queries keep the existing raw parser:
no percent/plus decoding, last duplicate wins, bare keys are present-empty,
and empty keys are ignored. For example:

```tinox
import tinox.core.http_server
import tinox.core.option

// Inside an annotation-driven route with @HttpContext ctx:
let header: Option<String> = ctx.request.findHeader("X-Trace")
if (header.isNone()) { ctx.response.status(400).text("X-Trace is required") }
else { ctx.response.text("trace=" + header.unwrap()) }
```

`getHeader`/`getParam`/`getQuery` and `QueryString::get` retain their String
signatures and empty fallback. `findHeader("X").unwrapOr("")` deliberately
opts back into that old contract. No compiler/LSP deprecations are added;
replacements must first be released and available to consumers. See the
[API inventory and migration boundaries](api-contracts.md) for legacy I/O
limitations and follow-up work.

### Try-Catch-Finally

Real and commonly used, including `finally` without a matching `catch`:

```tinox
try
{
    throw "x"
}
catch e: String
{
    println("caught: " + e)
}
finally
{
    println("finally block")
}
```

---

## Expressions

### Binary Operators (by precedence)

| Precedence  | Operators                    | Associativity |
|-------------|-------------------------------|---------------|
| 1 (lowest)  | `\|\|`                        | Left          |
| 2           | `&&`                          | Left          |
| 3           | `==`  `!=`                    | Left          |
| 4           | `<`  `<=`  `>`  `>=`          | Left          |
| 5           | `<<`  `>>`  `>>>`             | Left          |
| 6           | `+`  `-`                      | Left          |
| 7           | `*`  `/`  `%`                 | Left          |
| 8 (highest) | unary `-`, `!`, `~`            | Right         |

### Control Flow

```tinox
// If-else (the condition must be parenthesized)
if (x > 0)
{
    print("positive")
}
else if (x < 0)
{
    print("negative")
}
else
{
    print("zero")
}

// While loop
var i: Int32 = 0
while i < 10
{
    print(i)
    i = i + 1
}

// For loop
for item in collection
{
    print(item)
}

// Loop (infinite)
loop
{
    if (done) { break }
}
```

---

## Foreign Function Interface

The versioned C ABI of `runtime.h` and the ownership rules for native code are specified in
[docs/c-abi.md](c-abi.md) (`TINOX_ABI_VERSION`, #800).

`extern fn` declares a C function; the linker resolves the symbol. Link the
library with the `[native]` table of `tinox.toml` (`libs`, `lib_dirs`,
`rpath`, `pkg_config`, `objects`, `sources`; see the README).

```tinox
extern fn getpid() -> Int64
extern fn ffi_greet(name: String) -> String
extern fn ffi_not(b: Bool) -> Bool
```

**Type mapping (x86-64 / AArch64 System V):**

| Tinox | C |
|-------|---|
| `Int8` / `UInt8` | `int8_t` / `uint8_t` (sign/zero-extended at the call) |
| `Int16` / `UInt16` | `int16_t` / `uint16_t` (sign/zero-extended at the call) |
| `Int32` / `UInt32` / `Char` | `int32_t` / `uint32_t` / `uint32_t` code point |
| `Int64` / `UInt64`, enums | `int64_t` / `uint64_t` |
| `Float32` / `Float64` | `float` / `double` |
| `Bool` | `bool` (`_Bool`), zero-extended |
| `String` | `char*`, NUL-terminated UTF-8 |
| `Nothing` (return) | `void` |
| classes, `List<T>`, `Map<K,V>`, `Array` | opaque pointer to a Tinox heap object |

**Strings.** Tinox to C: the pointer is borrowed for the duration of the call;
C must not keep it. C to Tinox: the returned pointer is adopted as the
`String` without a copy, so it must be NUL-terminated and stay valid for the
life of the value: return a literal/static, or allocate the string with `tinox_alloc`
from `runtime.h`. Native code using the Boehm API directly requires a
`TINOX_GC=boehm` build. Memory from
`malloc` is never freed by the collector, and `free`ing it from C afterwards
leaves the `String` dangling. Embedded NUL bytes cannot cross the boundary.

**Threads.** `tinox_main` runs on the process main thread, and `spawn`ed tasks
are ordinary pthreads known to the garbage collector. An `extern fn` may block
the calling thread for as long as it likes (a GUI toolkit's `exec()` on the
main thread) while other tasks keep running and collecting; the collector
interrupts blocked threads with signals, so a blocking native call must
tolerate `EINTR` (every libc blocking call restarts transparently).

A thread the runtime did not create (a toolkit worker, a C library's
callback thread) must bracket its use of Tinox heap memory with
`tinox_thread_attach()` / `tinox_thread_detach()` from `runtime.h` (C sources
listed under `[native] sources` get the runtime directory on their include
path). Attach returns `0` when it attached the thread, `1` when the thread was
already known (the main thread, a `spawn`ed task) and a negative value when
the collector has no thread support; calls nest. Without it a collection
neither scans that thread's stack nor stops it, which crashes or corrupts
memory. **Never keep the only reference to a Tinox heap object in memory the
collector does not scan** (`malloc`, C++ objects, a plain C queue): copy the
data out or hand Tinox an `Int64` handle instead. `docs/gc-roots.md` lists what
both collectors scan and the native patterns that are not roots.

**Heap objects** (classes, lists, maps) are Tinox-internal layouts; only
functions provided by the Tinox runtime should read them. For your own
libraries pass `Int64` handles or primitives instead.

**Not supported** (compile-time error): function types (a closure is not a C
function pointer), tuples, nullable types, `Channel`/`Task` handles, `Nothing`
as a parameter, structs by value, variadic functions and out-pointers. Wrap
those in a C function with a supported signature.

Calls from C back into Tinox (callbacks) are not supported: evaluated in #488 and
deferred, because every use so far fits a polled queue (Tinox asks the library for
the next event) without exposing a Tinox function as a C function pointer.

Declaring the same `extern fn` in several files is allowed when the
signatures are identical; differing signatures are an error. The same holds
for a runtime symbol the compiler declares itself: redeclaring it identically
is harmless, a different signature is reported at the `extern fn`.

## Concurrency

`spawn`/`await` use POSIX threads (`pthread_create` in
`tinox_task_spawn`, `runtime/runtime.c`) and provide real parallelism. Tasks
are admitted under the runtime's task concurrency and queue-wait budgets;
each admitted task creates a thread, rather than a coroutine. `spawn` is a
unary expression applied to a call expression, and its result has type `Task<T>` for a call returning `T`:

```tinox
const handle: Task<Data> = spawn Main::fetchData(url)
// ... do other work ...
const result: Data = await handle
```

A static asynchronous method uses `async fnc`:

```tinox
async fnc fetchData(url: String) -> Data
{
    // ...
}
```

`await` preserves the task's result type, including classes, collections,
nullable values, narrow numeric values and `Nothing`. Repeated await returns
the cached result. Legacy opaque `Int64` task handles are still accepted, but
lose the result-type information; prefer `Task<T>` or inference. See the
[typed task fixture](../tests/e2e/typed_tasks/Main.tnx).

`scope { ... }` provides structured task lifetime and joins its children on
exit. Cancellation and deadlines are cooperative: blocking operations must
participate in cancellation checks, and an unresponsive child can trigger a
visible watchdog failure. See the [scope tests](../crates/tinox/tests/task_scopes.rs)
and [deadline tests](../crates/tinox/tests/task_cancellation.rs).

### Bounded executor for many small jobs

`spawn` creates one pthread per task. For many short jobs an explicit, bounded executor is cheaper: a fixed number
of reusable worker threads behind a bounded FIFO queue (#551). `spawn` itself is unchanged.

```tinox
const pool: Int64 = executorCreate(8, 1024)        // 8 workers, up to 1024 waiting jobs
const t: Task<Int64> = spawn Main::work(21) on pool // same Task<T> as a plain spawn
const result: Int64 = await t
executorShutdown(pool, true)                        // true: run accepted jobs first; false: reject + cancel
```

- `spawn f(x) on pool` takes the executor handle after `on` (contextual: `on` stays a valid identifier) and yields the
  same typed `Task<T>`. Results, `await`, thrown errors, `taskCancel`, deadlines, `scope { }` and the submitter's
  telemetry/service context behave as for a plain spawn.
- **Admission is bounded:** a full queue or a shut-down executor rejects the job. The handle comes back finished and
  failed (`executor queue full: too many waiting jobs`, `executor is shut down`), so `await` re-throws. There is no
  caller-runs fallback. Executor jobs do not count against `TINOX_MAX_TASKS`; the pool's workers and queue are the limit.
- **No nested waits:** a job cannot submit to, or `await` a job of, its own executor (it would occupy workers while the
  awaited job waits in the queue). Both fail with an error. Waiting on a different executor or on a plain `spawn` is fine.
  An executor job cannot be `taskDetach`ed.
- **Cancellation:** a job cancelled while it waits in the queue never starts (`Task cancelled`). Its `await` (or the
  owning scope) does not wait for a worker to reach it: the waiter takes it out of the queue and finishes it, even
  when every worker is busy (#801). `executorShutdown(pool,
  false)` rejects waiting jobs (`executor shut down before the job started`) and cancels running ones cooperatively;
  `executorShutdown(pool, true)` drains the queue first. Both return after every worker has exited. A running job that
  never reaches a cancellation checkpoint keeps `executorShutdown(pool, false)` waiting, as for scopes.
- **Worker reset:** after each job the worker clears the task scope, pending error, telemetry context and service
  state; queued job arguments are GC-rooted while they wait.
- `executorStat(pool, n)`: 0 workers, 1 queued, 2 active, 3 completed, 4 rejected, 5 peak queue length, 6 submitted,
  7 cancelled before they started. "Submitted" counts accepted jobs; "rejected" counts admission rejections (queue
  full, shut down) and accepted jobs the shutdown rejected; "completed" counts jobs that ran, also when they were
  cancelled while running. After shutdown, `submitted + admission rejections == completed + cancelled + rejected`.
- **Limits together (#801):** plain `spawn` is bounded by `TINOX_MAX_TASKS` (rejected, not queued, unless
  `TINOX_QUEUE_WAIT_MS` allows a bounded wait); executor jobs are bounded only by their executor's queue and do not
  use the task budget. Supported nesting: a job may await a plain `spawn` task or a job of another executor; it may
  not submit to or await its own executor (refused with an error, see above).
- **Cross-executor cycles are not detected.** Executor A's only worker awaiting a job on B, whose job awaits a job
  queued behind it on A, waits forever. Give such waits a deadline or cancel them: a `scope { taskSetDeadline(ms) }`
  around the submission ends the cycle with `Task deadline exceeded` within the deadline, withdraws the queued job and
  leaves both executors shut down cleanly (`tests/fixtures/task_admission`, MODE=cycle).
- Up to 256 workers, queue 1 to 1,000,000, 64 live executors (finished ones are reclaimed).

Measured against thread-per-task `spawn` (60,000 trivial jobs in batches of 256, 8 workers, same checksum, RSS about
28 MB for both): about 1,100 ms with `spawn` versus 60-130 ms with the executor; see `benchmarks/executor/results.md`.

`channel`, `send` and `recv` are implemented message-passing primitives:

```tinox
const inbox: Channel<Int64> = channel
send inbox -> 42
const value: Int64 = recv inbox
```

The runtime uses a mutex-protected FIFO queue; send enqueues a value and recv
waits for a value, checking task cancellation while blocked. `Channel<T>`
annotations provide the received element type. Class-valued channels are used
by the [AMQP-091 dispatcher](../crates/tinox-core-ext/amqp091/tinox/core/amqp091/AmqpConnection091.tnx),
and [cancellation tests](../crates/tinox/tests/task_cancellation.rs) use channels
for synchronization. Channels currently use opaque runtime handles and word
values, and send does not enforce the declared element type. The queue has no
capacity bound or close operation; these APIs do not establish a fully checked,
bounded channel contract. Broader semantic coverage is tracked in
[issue #518](https://github.com/subnix-work/tinox/issues/518).

---

## Annotations

Annotations are Tinox's primary mechanism for eliminating boilerplate —
the project's own convention (see this repo's `CLAUDE.md`) is to prefer a
declarative annotation over hand-written wiring wherever one exists. A
custom annotation can also be defined as plain library code via
`@annotation class Foo { ... }` (e.g. `@JsonSerializable` itself is
defined this way in `tinox.core.json`, not a compiler builtin).

This is not an exhaustive reference — see `docs.html`/`docs_en.html` (the
built-in annotations table, kept in sync with the compiler) for the full,
current list with parameters. The major built-in groups:

### REST Routing + Parameter Binding

`@GET`/`@POST`/`@PUT`/`@PATCH`/`@DELETE` + `@Path("...")` mark a method as
an HTTP route. Every parameter needs exactly one binding annotation —
`@PathParam`/`@QueryParam` (bind by the parameter's own name, no backward-
compatible "bare `ctx` parameter" shape exists), `@PostParam` (binds the
deserialized JSON body, target type must be `@JsonSerializable`), or
`@HttpContext` (opts into the raw request/response handle). The **return
type decides the response mode**: `-> HttpContext` is manual mode (the
handler builds `ctx.response` itself, e.g. for a dynamic 404 vs 200);
any other type (`@JsonSerializable` class, `List<class>`, String, Int64,
Int32, Bool) is auto-serialize mode — the compiler serializes the
returned value as the JSON response body itself.

```tinox
@GET
@Path("/users/:id")
fn getUser(@PathParam id: Int64, @HttpContext ctx: HttpContext) -> HttpContext
{
    // ... look up id, then either:
    ctx.response.status(404).json("{\"error\":\"not found\"}")
    return ctx
}

@POST
@Path("/users")
@StatusCode(201)
fn createUser(@PostParam user: User) -> User
{
    return user   // auto-serialized as the JSON response body
}
```

A missing/invalid `@PathParam`/`@QueryParam` short-circuits with HTTP 400
+ a JSON error body before the handler ever runs. Also available on
routes: `@Produces("...")`, `@Consumes("...")`, `@Auth("bearer"|"basic")`,
`@OIDCRolesAllowed("role", ...)`, and `@Blocking(workers, queue)` for a handler
that waits on slow I/O (its own bounded pool, so other routes keep answering;
see [docs/blocking-routes.md](blocking-routes.md)).

`@Auth("bearer"|"basic")` checks the `Authorization` header scheme and then calls
`AuthValidator::validate(authType: String, credential: String) -> Bool` with the scheme in lower case and the
credential after `Bearer ` / `Basic `; `false` answers 401. The program must define
`class AuthValidator { fnc validate(authType: String, credential: String) -> Bool }` and the entry file must import
it, otherwise compilation fails (the guard would reject every request). The validator is a static method, so it cannot
use injected components; read secrets from the environment.

`@Http3RestController(port, cert, key)` routes the exact same
`@GET`/`@PathParam`/etc. machinery over HTTP/3 (QUIC) instead of plain
TCP — the parameter-binding/auto-serialize codegen is shared between both.

### WebSocket and AMQP Endpoints

`@WebsocketEndpoint(port)` + `@OnOpen`/`@OnMessage`/`@OnClose` methods;
`@Amqp091Consumer(...)`/`@Amqp10Consumer(...)` for AMQP 0-9-1/1.0
consumers. Multiple instances of the same kind (but not
`@Http3RestController`) are allowed in one program.

### Dependency Injection / Component Scope

`@ApplicationComponent`/`@Startup` mark a class as an application-scoped
singleton (one shared instance, via a generated `_di_get()` getter; `@Startup`
ones are created eagerly); `@HttpRequestScoped` marks per-request instances (one
instance per request context, shared by every injection within that request).
`@Inject` fields are resolved by a checked component plan: providers are
initialized before the components that inject them, independent components by
class name, and `@OnStop` hooks run in exactly the reverse order. A cycle, a
missing or ambiguous provider, and a singleton injecting a request-scoped
component are compile errors (see `docs/framework-lowering-adapters.md`).

### Auto-Run Annotations / Auto-Run Programs

A class with `@Http3RestController`/`@WebsocketEndpoint`/
`@Amqp10Consumer`/`@Amqp091Consumer`, or a class with plain `@GET`/etc.
routes, is an "auto-run component" — the compiler spawns it on its own
thread at startup. The application bootstrap calls `Main.main()` and joins
the component threads. Multiple different auto-run kinds can coexist in the same
program (e.g. a REST controller and a WebSocket endpoint together). Every
compiled program with at least one auto-run endpoint prints a startup
banner (loaded modules, registered endpoints, boot time) unless
`[startup] banner = false` is set in `tinox.toml`.

### Other Built-Ins

`@Command` (generates argv-parsing CLI entry points, exempting the class
from the `class Main` requirement above), `@Test` (`tinox test`),
`@JsonSerializable`/`@DoNotSerialize` (library-defined, `tinox.core.json`),
`@Entity`/`@Table`/`@Column`/`@Id`/`@GeneratedValue` (database mapping),
`@Config`/`@Inject`, `@Log`/`@Timed`/`@Counted`/`@Gauge` (metrics),
`@Sensitive`/`@Masked` (redaction in logs/dumps).

---

## Compiler Version

`tinox.toml`'s `[package]` section must declare `compiler = "<version>"`, the
exact version of the compiler that builds the package. Any other running
compiler (and a missing field) is a hard error; there is one syntax per
compiler. Installed dependencies that declare a different version are rejected.

## Standard Library

The stdlib is split into a **core tier** (`crates/tinox-core`, bundled
with the compiler — collections, strings, math, I/O, etc.) and an
**extended tier** (`crates/tinox-core-ext`, published as independently
versioned packages to `tinox-central`, the project's own package
registry — HTTP/1.1/2/3 servers, WebSocket, AMQP 0-9-1/1.0, JWT/OAuth2/
OIDC, REST client/server, crypto, ZIP, and more). A project declares
extended-tier dependencies explicitly in `tinox.toml`'s
`[[dependencies]]` list.

For the current, authoritative module list with usage examples, see
`docs.html` (German) / `docs_en.html` (English) in the repo root, or
browse the published packages on tinox-central — this spec intentionally
does not duplicate that list, since it is added to frequently and would
go stale here.

### Raw SQL: `DB::raw`

`DB::raw(sql, params)` (package `tinox.core.db` 1.2.1, all three drivers since 1.2.4) runs one parameterized
statement for queries the ORM DSL cannot express (for example a pgvector
`ORDER BY embedding <-> $1`):

```tinox
const rows: List<Map<String, String>> = DB::raw(
    "SELECT id, name, note FROM items WHERE price > $1 ORDER BY id",
    ["5.00"]
)
for row in rows
{
    println(row.get("name") + " " + row.contains("note").toString())
}
```

- `$1`, `$2`, ... are bound from `params` (a `List<String>`; Postgres converts the
  text). **Always pass values through `params`**: the SQL text itself is not
  checked, so building it from untrusted input is an SQL injection.
- Each row is a `Map<String, String>` from column name to text value. A `NULL`
  column is absent from its row's map: test it with `row.contains(col)`.
- No matching rows give an empty list. A failed statement throws a catchable
  `String` containing the database error, like a failed ORM query or write.
  `try`/`catch` can handle it; `@Transactional` rolls back when it propagates.
  Uncaught errors still terminate the program. Failed statements are never retried
  automatically, including on connection loss.
- Inside `@Transactional` it runs on the transaction's connection; otherwise it
  uses a pooled connection per call.
- `dbPoolStat(n)` reads the PostgreSQL pool's cumulative counters (#822): 0 pool
  size, 1 connections in use, 2 acquisitions, 3 acquisitions that had to wait,
  4 total wait (microseconds), 5 longest wait (microseconds), 6 peak in use. A
  connection request waits without a time limit until one is free. Other drivers
  have no pool; calling it there terminates the program with an error.
- Drivers: `postgres`, `mysql` and `sqlite` (#562). With no `[database] driver`
  the build fails. The `$n` placeholders are the same everywhere (rewritten to
  `?` for MySQL/SQLite; a placeholder may repeat or appear out of order). SQL
  dialect differences (types, functions, `RETURNING`) are the caller's concern.
- A statement without a result set (`INSERT`/`UPDATE`/`DELETE`/DDL) returns an
  empty list; the affected-row count is not exposed. Values arrive as text and
  are never truncated (MySQL no longer cuts values at 511 bytes). A rejected
  statement follows the exception rules above.
- MySQL: a `NULL` column is now reported as NULL by the driver layer (it used to
  read as an empty string), which `DB::raw` and the ORM both see.

The [portable SQL fixture](../tests/fixtures/db_raw_portable/Main.tnx) runs
missing-table queries in two modes. With `MODE=catch` it catches the
driver error as a `String`, runs another query and exits successfully. With
`MODE=fail` it leaves the error uncaught and exits unsuccessfully with a
diagnostic. The [SQLite and MySQL tests](../crates/tinox/tests/db_raw_portable.rs)
check both outcomes. The [PostgreSQL test](../crates/tinox/tests/db_statement_errors.rs)
also checks connection reuse and rollback using an independent client.
Run the fixtures with SQLite, Docker and psql available.

```sh
scripts/check-no-skips.sh --profile ci -p tinox --test db_raw_portable --test db_statement_errors
```

---

## Tooling

| Component     | Status     | Notes                                            |
|----------------|-----------|---------------------------------------------------|
| Lexer          | Done       | Full Unicode support, string interpolation        |
| Parser         | Done       | AST, namespace/`fnc`, generics                    |
| Type Checker   | Done       | Classes, interfaces, enums, generics, annotations |
| Code Gen       | Done       | Hand-emitted LLVM IR backend                      |
| Runtime        | Done       | C runtime (Tinox and Boehm GC, I/O, threading, HTTP/WS/AMQP/TLS) |
| Formatter      | Done       | `tinox fmt` — Allman-style brace output           |
| LSP            | Done       | `tinox-lsp`, Eclipse plugin                       |
| REPL           | Done       | `tinox repl`                                      |
| `tinox doc`    | Done       | Generates per-package HTML docs                   |
| `tinox docker` | Done       | Minimal Docker image build from a project         |
| `tinox dev`    | Done       | Watch-mode rebuild + `tinox-devui` dashboard orchestration |
| Package registry | Done     | `tinox install`/`add`/`package`, tinox-central    |
| Debugger       | Not implemented | No dedicated debugger; runtime bugs are debugged via `gdb`/signal handlers directly on the C runtime |

---

## Numeric Semantics

- **Conversions.** Only value-preserving widening is implicit: `Int8 -> Int16
  -> Int32 -> Int64`, `UInt8 -> UInt16 -> UInt32 -> UInt64`, an unsigned type
  to any wider signed type, `Float32 -> Float64`. Narrowing, `Float -> Int`,
  and `Int64 -> Float` are compile errors for any expression (names, literals,
  arithmetic, fields, elements, call results); convert explicitly (`x as Int32`, `x.toFloat()`, `f.toInt()`). An integer literal is
  range-checked against the declared type (`const b: Int8 = 200` is an error)
  and may initialize any float type; an integral float literal may initialize
  an integer type. Integer arguments may feed float parameters.
- **Floating-point comparisons.** For `Float32` and `Float64`, `a != b` has the
  same result as `!(a == b)`. If either operand is NaN, `!=` returns `true`
  and `==`, `<`, `<=`, `>` and `>=` return `false`. This includes comparisons
  of a NaN with itself. Positive and negative zero compare equal. Infinities
  compare equal only when they have the same sign.
- **Unsigned.** `UInt64` compares, divides, takes remainders and prints as an
  unsigned value. When a `UInt64` meets any other integer, the `UInt64` wins.
  A decimal literal above `Int64` max (up to `18446744073709551615`) has type
  `UInt64`; assigning it to a signed type is a compile error.
- **Shifts.** Both operands must be integers. The left operand determines
  the result type and bit width. `<<` discards bits shifted out of that width,
  `>>` fills with zeros, and `>>>` copies the high bit, including for an
  unsigned operand. With `Int8` value −2 and count 1, the three results are
  −4, 127 and −1 respectively. Counts range from zero through width minus
  one. A negative or out-of-range literal is rejected at the count's source
  span during type checking. An invalid runtime count terminates with a
  diagnostic before conversion to the left operand's width. Cast the left
  operand explicitly when a wider shift is intended. See the
  [shift and promotion tests](../crates/tinox/tests/shift_contract.rs).
- **Overflow.** Integer `+ - *` wrap in two's complement in the width of the
  operand type: `Int8 127 + 1` is `-128`, `UInt8 255 + 1` is `0`. An integer
  literal operand adopts the other operand's narrower integer type when its
  value fits; mixing two different integer types promotes to `Int64` (or to
  `UInt64` if one side is `UInt64`). Division and remainder by zero abort.
  There is deliberately no trapping overflow check: hashes and checksums in
  the standard library rely on wrapping.

Lambda parameters need a type unless the context supplies it: `const f = (a, b)
=> a + b` is an error ("cannot infer the type of lambda parameter"), while
`xs.map(x => x * 2)` and a binding with a declared function type infer it.
Assigning to a variable captured from an enclosing function inside a closure is
a compile error (closures capture by value).

## Strings

A `String` is a sequence of bytes, not of code points. `s.len()` counts bytes
and `s[i]` is the byte at index `i` (an `Int64`). Likewise, `for byte in s`
iterates unsigned byte values as `Int64` (0–255), including each individual
byte of a UTF-8 sequence; iteration elements are not `String` or Unicode
scalar values. `charAt`/`substring` abort
when an index is out of range, and `substring` aborts rather than split a
multi-byte UTF-8 sequence. NUL escapes (`\0`, `\x00`) are rejected in string
literals because strings are NUL-terminated at runtime. `toInt()`/`toFloat()`
are strict: malformed text aborts; test with `isInt()`/`isFloat()` first.

`s.indexOf(needle[, from])` returns the first matching byte offset at or after
`from` (default 0), or -1 when absent. A negative `from` is treated as 0;
`from > s.len()` returns -1, including for an empty needle. An empty needle
matches at `from` when it is within `0..s.len()` (inclusive). The offset and
result count bytes, including inside a UTF-8 sequence; this search does not
extract or validate a substring. The needle must be a `String` and `from`
must be an integer.

`s.chars()` returns `List<String>` with one Unicode scalar value per element,
validating the entire input as UTF-8 first. For example, `"hé…😀".chars()` has
four elements, while `"é".chars()` has two (a letter and a combining accent).
This is code point iteration, not grapheme segmentation or normalization.
Empty input returns an empty list. Malformed UTF-8 from native APIs aborts with
the first invalid byte offset. The operation takes O(bytes) time and allocates
an O(code points) list plus a separate short string for every scalar value.
Use `for ch in s.chars()` when a consumer needs complete Unicode characters;
existing byte offsets and `charAt` retain their current behavior.

`import tinox.core.unicode` adds explicit code point operations on top of the byte model:
`Unicode::codePoints(s)` (`List<Int64>` of scalar values), `codePointCount`, `fromCodePoints`,
`byteOffset(s, index)` (code point index to byte offset, for `substring`), `isValid`, and the full
default `toUpper`/`toLower` mappings of Unicode 16.0 (no locale, no context rules: a capital sigma
always lowers to U+03C3). Every function validates its input and throws a catchable error with the
first malformed byte offset; nothing is replaced. Units are never mixed implicitly: `len()`/`s[i]`
count bytes, `Unicode::*` counts code points, and grapheme clusters and normalization (NFC/NFD) are
not provided (`"e"` + U+0301 is two code points).

## Regular Expressions

The regex module uses POSIX extended syntax. The Perl classes `\d \D \s \S \w
\W` are translated to POSIX bracket expressions. Public `Regex` methods throw
a catchable String error for an invalid pattern; `Regex::isValid(pattern)` checks
syntax without throwing. Existing methods are case-sensitive; the corresponding
`WithOptions` methods accept an explicit `ignoreCase` Boolean. These guards
compile the pattern before execution, which compiles it again. Legacy raw
`regex*` builtins still abort on invalid patterns. See [Regex contracts](regex.md)
for the matching, error and compatibility boundaries.

## Call Shape

`fnc` declares a static method (call it as `Type::m()`), `fn` an instance
method (call it as `value.m()`). An instance `fn` that never uses `this` may
still be called statically (the standard library relies on it), but the
compiler warns for such methods declared in the project itself: declare them
with `fnc`. An instance `fn` that does use `this` needs its receiver; mixing
the two shapes is an error whose message names the correct form. `static`, `ref` and `for (x in xs)` are not
Tinox syntax: use `fnc`, a different identifier, and `for x in xs`.

## Language conformance rules

This index specifies the guarantees checked by the
[semantic matrix](../tests/fixtures/semantic_matrix/README.md).
The [versioned coverage summary](current/language-rules.json) links the
positive and boundary fixtures and records their expected outcomes. The
listed cases sample each rule.

### ARITH-001 Integer addition

Addition wraps at the integer result width. An integer literal that fits
the other operand's narrow integer type uses that type for the operation.
See [Numeric Semantics](#numeric-semantics).

### EQUAL-001 Floating-point equality

For Float32 and Float64, inequality complements equality. NaN compares
unequal to every value, including itself. Signed zeros compare equal.
Positive and negative infinity compare unequal.

### NULL-001 Nullable strings

A String? binding accepts a string or null. An empty string compares
unequal to null. A String binding rejects a null literal at type checking.

### MUTATE-001 Local reference aliasing

Assigning a List or a class instance to another binding preserves object
identity. A List passed to a method likewise retains its identity. Mutations
to that shared object are visible through its other references.

### ERROR-001 Exception cleanup

A pending return or String exception runs enclosing finally blocks in
order from innermost to outermost. An explicit return in a finally block
replaces a pending return. An uncaught String exception terminates an
ordinary executable with a diagnostic.

### INIT-001 Local default values

An uninitialized local var with a declared integer or floating-point type
starts at zero. Bool starts at false and String starts empty. A later
assignment changes that binding.

### TASK-001 Typed task results

Awaiting a Task<T> yields T. Awaiting an already completed task again
returns its cached result without running the callee again.

### Open design decisions

- Shift-count validation and mixed-width promotion need broader coverage (#771).
- Nullable values across collection operations and serialization need a
  consistent contract (#772).
- Object field initialization order and mutation through nested references
  need more coverage (#781).
- Channel closure, task failure observation and shared-memory ordering are
  tracked separately (#775, #778, #779).

### Implementation notes

Tinox lowers integer addition to LLVM IR and runs spawned work on POSIX
threads. These are implementation choices. The rules above constrain the
observable results, including when a different lowering or scheduler is used.

## Tooling Notes

`tinox fmt` is a layout-only formatter: it re-indents and normalizes spacing
and keeps comments and token order. `tinox check` without arguments checks
every file under `src/` and `tests/`.

## Future / Known-Incomplete Areas

- `trait` — reserved keyword, unimplemented in practice (no real usage
  found anywhere in the codebase).
- Channels are implemented and used, but still have weaker element checking
  than `Task<T>`, an unbounded queue and no close operation; see
  [Concurrency](#concurrency). Cancellation is cooperative rather than forced.
- Generic bounds (`<T: X>` / `where` clauses) — parsed in some contexts
  but not exercised in real code.
- `T?` (nullable types) — parsed and type-checked, but most stdlib APIs
  prefer sentinel returns over nullable types in practice.
- Pattern-matching exhaustiveness is checked for enum `match` only; other scrutinee types are not checked.
- Macros.
