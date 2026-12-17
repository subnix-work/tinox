# Absence and recoverable error contracts

Issue #306. Optional HTTP lookups and the original migration inventory are
preserved below. The checked filesystem additions build on #353 and #508.

## Checked filesystem operations

`Fs::tryReadFile`, `tryWriteFile`, `tryAppendFile`, `tryCopyFile`,
`tryMoveFile` and `tryDeleteFile` return `IoResult<T>`. Check `isErr()` and
inspect `failure().operation`, `.target`, `.code` and `.cause`. Error fields
are captured per operation; errno numbers are OS-specific and messages are
for diagnostics, not parsing. Keep the snapshot when returning an error.
Mutation success carries `true`; reads carry text, including a successful
empty string. A missing file is a failed read, whereas `Fs::stat` retains its
existing nullable absence contract. Never pre-check existence before a read.

```tinox
import tinox.core.fs

const result = Fs::tryReadFile("settings.txt")
if (result.isErr())
{
    const failure = result.failure()
    println(failure.message())
}
else
{
    println(result.unwrap())
}
```

Reads reject embedded NUL with EILSEQ rather than silently truncating; use
Bytes for binary content. A read/close error discards all partial text. Writes
and appends capture write and final flush/close errors. They are not atomic:
a failure can leave a partial destination. Copy streams binary input through
a fixed 64 KiB scratch buffer, rejects source/destination inode aliases before
truncating, and never removes the source, including after destination failure.
Move uses atomic OS rename; EXDEV is an explicit failure, with no hidden
copy/delete fallback. Rename failure identifies the source as the target;
callers retain both supplied paths. These contracts do not promise fsync
persistence, rollback, encoding validation beyond NUL, or concurrent mutation
isolation. Resources close on every operational return path.

Compatibility is additive: legacy APIs retain their signatures and behavior.
Migrate `Fs::readFile(path)` to `Fs::tryReadFile(path)`, handle failure first,
and only then unwrap. Do not replace an error with an empty string unless the
application explicitly chooses that fallback. No legacy API is deprecated
before a released replacement and an announced compatibility window exist.

`IoResult<T>` is a domain outcome with its error snapshot in the same object;
`Result<T>` remains the existing String-error type with one generic parameter.
Do not introduce a second Result arity or a runtime Any for this migration.
Typed exception work is tracked independently in #524 on `bugfix/issues`;
IoFailure is intentionally not named IoError and requires no exception ABI
change. `unwrap()` is the explicit conversion to the current exception
mechanism. Expected filesystem failures can be handled without throwing.

Verification: `cargo test --release -p tinox --test io_outcomes` compares
binary copies and rename/delete effects against Rust/OS file operations,
checks NUL input, missing/open/read errors and `/dev/full` flush failures,
and repeats failed operations to exercise cleanup. The HTTP contract suite
remains `cargo test --release -p tinox --test api_contracts`.

The following inventory describes the original first slice, including legacy
contracts. Its deferred filesystem operations now have the additive checked
alternatives above; it does not claim all service APIs have migrated.

## Contract inventory (#805)

`docs/api-contracts.toml` is the machine-readable inventory for:

- the core collections (`Stack`, `Queue`, `Set`, `Cache`, `LruCache`);
- the filesystem (`Fs`);
- the request and JSON entry points of the supported service stack (`HttpRequest`, `Json`).

Every public member of those classes has an entry with the following fields:

- `signature`: the exact exported signature;
- `contract`: one or more families, in the order a caller meets them;
- `failure`: what happens in each failure case;
- `mutation`: what the call changes (receiver, argument or filesystem);
- `ownership`: whether the result is new, or shares storage with the receiver or inputs;
- `thread_safety`;
- `blocking`;
- `cancellation`: whether the call is a task cancellation point.

| Family | Meaning | Caller action |
| --- | --- | --- |
| `absence` | a legitimate "no value": `Option`, nullable `T?`, a documented `false` | check presence, keep `Some("")` distinct from `None` |
| `recoverable` | an expected failure returned as a value (`IoResult`, `Result`, a domain outcome) | handle the failure before unwrapping |
| `typed-exception` | a documented, catchable `@Throws` class | catch the type at a boundary that can act on it |
| `string-exception` | a catchable String throw (legacy exception form) | catch `String`; do not parse the message |
| `termination` | a runtime abort the caller cannot catch | establish the precondition before the call |
| `sentinel` | legacy: a failure looks like an ordinary value and its cause is lost | migrate to the checked alternative |
| `infallible` | no failure path beyond allocation | none |

`unknown` is allowed for a family or a field only together with a `follow_up` issue.

`scripts/api_contracts.py check` runs in `make docs-check`. It asks the compiler for the exported
members (`tinox describe --file`) and fails when:

- a public member is unclassified;
- an entry outlives its member;
- a signature changed;
- a field is missing;
- an `unknown` has no follow-up;
- a family used by the inventory has no migration example below.

It also runs every example below and compares its output with the `// expect:` lines.

**Migration policy.** Contracts change additively. A checked alternative is added next to the
legacy API, the legacy signature and behavior stay as they are, and the inventory records both:

- The legacy member is classified `sentinel` with a `follow_up`.
- The new member gets its real family.

Deprecation needs a released replacement, a migration example here and an announced
compatibility window. Callers are never broken silently: changing a signature fails this check
until the entry is reclassified on purpose.

**Hazards recorded by the first inventory:**

- `Fs::copyFile` turned a missing or unreadable source into an empty destination, and
  `Fs::moveFile` then deleted that source. Fixed in #807: both now throw `IoError`, and the source
  is only deleted after a successful copy.
- `Cache::new` accepts `maxSize < 1`, and the first `set` then terminates the process.
- `Json::parse`/`getField` return `null` both for invalid input and for a missing key (#935).
- `Fs.mutationResult` and `Fs.decodeInfo` are internal helpers that are public only by accident.

### Recoverable results for filesystem, numbers and regex (#807)

Each row compares the selected legacy method with the recoverable path for the four outcomes a
caller has to tell apart. Every recoverable failure can be handled without ending the process
(`tests/e2e/recoverable_errors`).

| Method | Success | Absence / no value | Malformed input | Operating-system failure |
| --- | --- | --- | --- | --- |
| `Fs::readFile` (before) | text | `""`, same as an empty file | n/a | `""` |
| `Fs::tryReadFile` (after) | `ok(text)`, `ok("")` for an empty file | `err`, `ENOENT` in `failure()` | n/a | `err` with operation, target and cause |
| `Fs::copyFile` (before) | copies | a missing source became an empty destination | n/a | `IoError` only for the write |
| `Fs::copyFile` (after, fixed in place) | copies | `IoError`, no destination | n/a | `IoError` |
| `Fs::moveFile` (before) | moves | empty destination, source deleted | n/a | source deleted even when unreadable |
| `Fs::moveFile` (after, fixed in place) | moves | `IoError`, source kept | n/a | `IoError`, source kept |
| `String.toInt()` (unchanged) | value | n/a | terminates the process | n/a |
| `Strings::parseInt` (new) | `ok(value)`, `ok(0)` for `"0"` | n/a | `err("invalid Int64: ...")`, also when out of range | n/a |
| `String.toFloat()` (unchanged) | value | n/a | terminates the process | n/a |
| `Strings::parseFloat` (new) | `ok(value)` | n/a | `err("invalid Float64: ...")`, also when out of range | n/a |
| `Regex::findFirst` (unchanged) | first match | `""`, same as an empty match | `RegexError` | n/a |
| `Regex::find` (new) | `some(match)`, `some("")` for an empty match | `none` | `RegexError` | n/a |

The legacy paths are unchanged except `copyFile`/`moveFile`. Their old behavior silently
destroyed data, so they were fixed in place and keep their signatures. The JSON parse and
lookup gaps are tracked separately because they ship with a `json` package release.

### Collection aliasing and copy semantics (#806)

Every covered operation falls into one of three contracts. The table is published
machine-readably as `collection_contracts` in `tinox reference` (`docs/current/reference.json`).
`crates/tinox/tests/collection_contracts.rs` verifies it in Debug and Release builds, for empty,
singleton, duplicate and nested inputs, by mutating each result after the call.

| Contract | Operations | What a caller observes |
| --- | --- | --- |
| New, independent list (shallow) | `List.sort()`, `reverse()`, `slice(from, to)`, `filter(f)`, `map(f)`, `Map.keys()`, `Map.values()`, `Sort::quickSort/mergeSort/insertionSort`, `Arrays::bubbleSort/reverseInt` | The receiver or argument is unchanged, and mutating the result never changes it. Elements are copied shallowly: a nested list, map or object is the same instance in both. |
| In place | `List.push`, `pop`, `insert`, `removeAt`, index assignment, `Map` index assignment, `insert`, `remove` | The receiver itself changes; there is no copy. |
| Shared (alias) | assignment (`var b = a`), passing a list or map as an argument, `Map.get`/`m[key]` of a stored list or object | Both names refer to the same container. Copy explicitly with `slice(0, xs.len())` when an independent list is needed. |

**Compatibility (corrected behavior).** Before #806, `Sort::quickSort`, `Sort::mergeSort` and
`Sort::insertionSort` sorted their argument in place and returned that same list, while the
built-in `sort()` and `Arrays::bubbleSort` copied. Now all of them return a new list and leave
the argument unchanged (Bug 544, #939). Code that called a `Sort` function only for its side effect, ignoring
the result, must now use the returned list. Calls through the built-in method table that name
a method which does not exist (for example `xs.unique()`) are now reported as
"List has no method \`unique\`" (Bug 543, #938) instead of an internal `Array_unique` name with an
import hint.

### Migration: absence

```tinox
import tinox.core.cache
import tinox.core.option

class Main
{
    fnc main() -> Int32
    {
        const cache: Cache<String, Int64> = Cache::new(16)
        Cache::set(cache, "zero", 0)
        // A stored 0 and a missing key are different answers.
        const hit = Cache::get(cache, "zero")
        if (hit.isSome())
        {
            println("cached " + hit.unwrap().toString())
        }
        if (Cache::get(cache, "missing").isNone())
        {
            println("missing is absent")
        }
        return 0
    }
}
// expect: cached 0
// expect: missing is absent
```

### Migration: recoverable

```tinox
import tinox.core.fs

class Main
{
    fnc main() -> Int32
    {
        const result = Fs::tryReadFile("/nonexistent/settings.txt")
        if (result.isErr())
        {
            println("cannot " + result.failure().operation + " settings")
            return 0
        }
        println(result.unwrap())
        return 0
    }
}
// expect: cannot read settings
```

### Migration: sentinel

Replace the legacy call with its checked alternative. Do not test the sentinel value: for
example, `Fs::readFile(path) == ""` is also true for an existing empty file.

```tinox
import tinox.core.fs

class Main
{
    fnc main() -> Int32
    {
        // Before: const text = Fs::readFile(path)  (missing file and empty file both give "")
        const outcome = Fs::tryReadFile("/nonexistent/input.txt")
        if (outcome.isErr())
        {
            println("failed: " + outcome.failure().target)
        }
        // tryMoveFile is an atomic rename (same device only); Fs::moveFile also crosses devices.
        const moved = Fs::tryMoveFile("/nonexistent/a", "/nonexistent/b")
        println("move ok: " + (!moved.isErr()).toString())
        return 0
    }
}
// expect: failed: /nonexistent/input.txt
// expect: move ok: false
```

Numbers and regular expressions have the same shape. `String.toInt()`/`toFloat()` terminate
the process on malformed input, `Strings::parseInt`/`parseFloat` return a `Result`. `Regex::findFirst`
returns `""` both for no match and for an empty match, `Regex::find` returns an `Option`.

```tinox
import tinox.core.string
import tinox.core.regex
import tinox.core.result
import tinox.core.option

class Main
{
    fnc main() -> Int32
    {
        // Before: const port = "80a".toInt()  (terminates the process)
        const port = Strings::parseInt("80a")
        if (port.isErr())
        {
            println(port.getError())
        }
        println("retries: " + Strings::parseInt("0").unwrapOr(3).toString())
        // Before: Regex::findFirst("x*", s) == ""  (no match and an empty match look the same)
        const found = Regex::find("[0-9]+", "no digits")
        println("digits found: " + found.isSome().toString())
        return 0
    }
}
// expect: invalid Int64: "80a"
// expect: retries: 0
// expect: digits found: false
```

### Migration: typed-exception

```tinox
import tinox.core.collections

class Main
{
    fnc main() -> Int32
    {
        const stack: Stack<Int64> = Stack::new()
        try
        {
            stack.pop()
        }
        catch (e: EmptyCollectionError)
        {
            println("nothing to undo: " + e.message)
        }
        return 0
    }
}
// expect: nothing to undo: Stack is empty
```

### Migration: string-exception

Catch the String at a boundary and keep the message for diagnostics only. Prefer a checked
alternative (`isNone()` before `unwrap()`) where one exists.

```tinox
import tinox.core.option

class Main
{
    fnc main() -> Int32
    {
        const value: Option<Int64> = Option::none()
        try
        {
            value.unwrap()
        }
        catch (e: String)
        {
            println("caught a String error")
        }
        println("present: " + value.isSome().toString())
        return 0
    }
}
// expect: caught a String error
// expect: present: false
```

### Migration: termination

A termination cannot be caught, so the caller must establish the documented precondition before
the call.

```tinox
import tinox.core.cache

class Main
{
    fnc main() -> Int32
    {
        const configured: Int64 = 0
        // Cache::set terminates the process when maxSize < 1.
        const size: Int64 = if (configured < 1) { 1 } else { configured }
        const cache: Cache<String, Int64> = Cache::new(size)
        Cache::set(cache, "k", 1)
        println("cache size " + size.toString())
        return 0
    }
}
// expect: cache size 1
```

## Contract choice

| Situation | Contract for new library APIs | Caller action |
| --- | --- | --- |
| Lookup can legitimately have no value | `Option<T>` | Check presence; keep `Some("")` distinct from `None` |
| Expected operation can fail | Existing `Result<T>` with a descriptive String error | Check status, preserve diagnostic context |
| Stable error categories or retry metadata are required | Explicit domain outcome object | Inspect documented fields, never parse a diagnostic message |
| Programming/precondition/setup failure | Documented exception or existing hard runtime failure | Catch exceptions at an appropriate boundary; fix invalid setup |
| Operation can fail or succeed with no value | `Result<Option<T>>`, only if both states are meaningful | Handle failure before absence |

`T?` remains available in the language, but new lookup APIs should not offer
both nullable and Option alternatives for the same absence. Do not wrap an
existing ambiguous sentinel in Option or Result: once the underlying cause
has been discarded, a wrapper cannot reconstruct it.

`Result<T>` keeps its String error and generic arity. A general
`Result<T,E>` and allocation changes are deferred to separate work with
concrete consumers and measurements. A domain outcome must carry status and
payload together; avoid adding thread-global "last error" state.

`unwrap` is an explicit choice to throw: Option throws `"Option is None"`,
Result throws the original error. Combinators propagate callback exceptions;
they do not silently turn them into None/Err. Cleanup belongs in `finally`
or an existing explicit close path, including when returning an Err. These
rules do not claim runtime aborts are catchable or change existing exception
semantics.

## Source inventory and migration boundaries

This inventory records the initial migration surface and related public API
families. It is not a claim that all library sentinel contracts have migrated.
Source paths are relative to `crates/` unless marked otherwise.

| Public API / source | Existing behavior | Classification and migration |
| --- | --- | --- |
| `HttpRequest.getHeader` (`tinox-core-ext/http_server`) | `""` for absent or present-empty; exact map spelling first, then case-insensitive scan | Absence: additive `findHeader -> Option<String>` |
| `HttpRequest.getParam` | Case-sensitive map lookup; `""` for absent or present-empty | Absence: additive `findParam -> Option<String>` |
| `HttpRequest.getQuery`, `QueryString::get` | Raw parser; `""` for absent, bare key, or empty value; last duplicate wins, empty keys ignored | Absence: additive `findQuery` / `QueryString::find` |
| `Cache::get`, `LruCache::get` (`tinox-core/.../cache`) | `Option<V>` already | Keep existing explicit absence |
| `Option.unwrap`, `Result.unwrap` | Throw a String on None/Err | Deliberate precondition / exception conversion; unchanged |
| `Stack.pop/peek` (`tinox-core/.../collections`) | Throw `"Stack is empty"` | Existing throwing precondition; optional variants are future work |
| `Env::getVar`, `envGet` (`runtime/runtime.c`) | `""` for unset and present-empty variables | Absence; future optional API must inspect environment presence directly |
| `Regex::findFirst`, `regexFindFirst` (`runtime/runtime.c`) | Public `Regex::findFirst` throws for invalid syntax; raw `regexFindFirst` aborts. Both return `""` for no match or an empty match. | Invalid input is visible. `Regex::find` returns `Option<String>`, which separates no match (none) from an empty match (`some("")`) (#807). See [Regex contracts](regex.md). |
| `Fs::readFile`, `fileReadAllText` (`runtime/runtime.c`) | Open failure returns `""`; reads can return partial text without reporting read/close errors | Unchanged legacy path; checked alternative `Fs::tryReadFile` |
| `Fs::writeFile`, `fileWriteAllText` | Open/write/close errors are discarded | Expected operational failure; requires a new checked runtime operation |
| `Fs::stat/isFile/isDirectory/isSymlink/listEntries/rename/deleteDirectory/deleteDirectoryRecursive/realPath/homeDirectory` | Checked additive filesystem APIs; stat returns nullable absence only for ENOENT/ENOTDIR, other failures throw; mutations and enumeration expose errors | Explicit #508 nullable contract; see [filesystem contracts](filesystem.md). Existing empty-only deleteDirectory now throws on failure |
| `Fs::appendFile` | Failures are discarded | Unchanged legacy path; checked alternative `Fs::tryAppendFile` |
| `Fs::copyFile/moveFile` | Since #807: bounded copy that throws `IoError`; move deletes the source only after a successful copy | Fixed in place (the old behavior lost data); `tryCopyFile`/`tryMoveFile` return `IoResult` |
| `String.toInt/toFloat` (`tinox_string_to_int`) | Terminate the process on malformed or out-of-range input | Precondition (`isInt`/`isFloat`), or the recoverable `Strings::parseInt/parseFloat -> Result` (#807) |
| `File::exists`, `fileExists` | Uses `fopen`; false can mean missing or inaccessible | Existing predicate cannot diagnose an I/O failure |
| `Socket` (`tinox-core/.../socket`) | Raw descriptors, `-1`, Bool, or String results | Expected network failure; migrate only with captured OS detail and documented close ownership |
| `Process::run`, `ProcessResult` | Captures stdout/stderr, exitCode, timedOut; documents signal/127 conventions | Existing domain outcome; preserve detail and timeout status |
| `Validation` predicates | Bool answers to validation questions | Intentional predicates; do not turn every false into a Result |

I/O follow-up must capture the operation, path and OS cause at failure time,
close handles on every path, distinguish empty success from failed/partial
reads, and report write/flush/close failures. Copy/move must not delete a
source after a failed destination write. Checking `exists` before reading is
insufficient and introduces a race. The original first slice shipped no I/O Result methods; the new checked runtime
operations above now capture those failures directly.

## HTTP migration

An annotation-driven handler can treat a missing header separately from an
empty one:

```tinox
import tinox.core.http_server
import tinox.core.option

class TraceController
{
    @GET("/trace")
    fnc trace(@HttpContext ctx: HttpContext) -> HttpContext
    {
        let trace: Option<String> = ctx.request.findHeader("X-Trace")
        if (trace.isNone())
        {
            ctx.response.status(400).text("X-Trace is required")
        }
        else
        {
            // This branch includes a present-empty header.
            ctx.response.text("trace=" + trace.unwrap())
        }
        return ctx
    }
}
```

Import `tinox.core.option` as well as `tinox.core.http_server` when naming
`Option<String>`. For an intentional fallback, migrate
`ctx.request.getQuery("search")` to
`ctx.request.findQuery("search").unwrapOr("")`. To preserve the distinction,
check presence before unwrapping. The optional getters do not validate or
URL-decode values. A bare `?search` is present-empty; a missing `search` is
None. Duplicate query parameters retain the last value.

Existing String getters remain supported with unchanged signatures and
fallbacks. There are no deprecation annotations, warnings, compiler changes,
or LSP changes in this increment. Deprecation requires a released replacement,
migration examples and a separately announced compatibility window.

## Verification and release

`crates/tinox/tests/api_contracts.rs` stages the actual workspace request,
query, JSON, Option and Result sources, avoiding registry installations that
would silently test an older HTTP package. Its fixture checks missing,
empty and nonempty values, header casing and exact-match precedence, query
parser compatibility, legacy getter calls, detailed Result errors, exception
propagation and `finally` cleanup. It does not start a server or add protocol,
spawn/await or timing behavior; wire-parser behavior is outside this slice.

Run `cargo test --release -p tinox --test api_contracts --test io_outcomes`
and the final background `make check` gate before committing. The checked I/O
suite also injects partial-read and close failures through a test-only libc
shim and verifies that the first error survives cleanup. No partial payload
is exposed on failure.

No package is published or version bumped here. Before publication, bump the
HTTP package version and add its generated immutable
`docs/tinox-core/http_server/<new-version>/docs.html`; preserve all existing
version pages. The parallel German/English language references describe the
new policy now. See `CLAUDE.md` for the package-doc generation procedure.
