# Allocation elimination in checked JSON serializers (#709)

**Decision — do not port the extra compiler switch from [#711](https://github.com/subnix-work/tinox/pull/711).**
The historical optimization saves about 48 Boehm bytes per scalar object.
On supported Linux/glibc systems the current default already renders both
scalar and nested objects through a local builder. The old code would
duplicate that mechanism. Keep the existing Boehm fallback. Reconsider a
shared implementation for Boehm if workloads on that path show sustained
memory or latency benefits, including under concurrent traffic and on ARM64.

## What was measured

The [service workload](../service_latency/BenchController.tnx) allocates 200
Items, strings, a list and a Report per request. Items remain observable
through the list. Separately, generated code allocates a private builder
header per serialization. [Main.tnx](Main.tnx) isolates this second source
by serializing a single pre-existing Item 100,000 times. The result buffer
must survive the call.

[Historical raw data](historical.json) comes from the same 2.9.8 compiler,
runtime and dependency set in both arms. Only the compile-time environment
variable `TINOX_EXPERIMENT_LOCAL_JSON_BUILDER` changes between 0 and 1.
The medians below use four fresh processes per cell on one shared Linux
x86-64 host. Order reverses each trial. Application builds use a warmed
runtime cache and forced recompilation including linking.

| Historical Boehm metric | Control | Prototype |
|---|---:|---:|
| Focused allocated bytes, release | 32,001,344 | 27,200,032 |
| Focused allocated bytes, debug | 32,001,560 | 27,200,032 |
| Focused allocated bytes, debug + checked | 32,001,776 | 27,200,304 |
| Focused release used estimate after GC, KiB | 16 | 16 |
| Focused release build, ms | 322.2 | 322.1 |
| 100 HTTP reports, allocated bytes | 12,730,360 | 11,764,848 |
| Service RSS after requests, KiB | 9,540 | 9,578 |
| Service reserved heap, KiB | 968 | 968 |
| Median of service latency medians, ms | 0.1104 | 0.1085 |
| Service build, ms | 451.3 | 452.2 |

The HTTP reduction of 7.58% is consistent with the focused result
(200 × 48 bytes per report). All four allocation measurements separate
from the controls. HTTP medians overlap at 0.109–0.115 vs 0.103–0.110 ms
(rounded). Neither build cost nor a retained-memory or latency improvement
is established. RSS is a snapshot. Boehm's used estimate includes
conservative roots and page rounding. The two stats calls add overhead.

[Current raw data](current.json) checks 2.9.11 at `cfcbc713`. With
`TINOX_GC=tinox`, the focused release counter reports 6,900,016 bytes and
the service reports 6,345,428. With `TINOX_GC=boehm`, the respective
medians are 32,001,344 and 12,728,528. **Changing collectors changes
accounting and runtime behavior.** These figures cannot isolate an
optimization. The raw `reserved_heap_bytes` field records Debug.memoryUsage
for both collectors. Only Boehm reports a reserved heap there. See the
[earlier same-collector study](../local_gc/README.md#reducing-allocation-during-json-serialization-and-sweeping-whole-slabs)
for combined serializer and sweep changes.

## Preconditions and checks

* [The prototype](https://github.com/subnix-work/tinox/commit/5814fe3e4f175d42c3a3ca162ea2b1a377ba36ab)
  accepts a nonempty field set with checked Int, Float, Bool or String
  semantics. Missing facts and other types fall back. The harness inspects
  LLVM calls in every build. Only Item uses the prototype wrapper. Report
  contains a list and stays on the heap path. In [current lowering](../../crates/tinox-codegen/src/codegen.rs)
  both call `tinox_json_render` for Tinox GC, both call `jsonBuilderCreate`
  for Boehm.
* A C frame owns the header. The synchronous generated writer only borrows
  its opaque handle. Scalar helpers neither retain the handle nor dispatch
  user callbacks. The prototype returns a managed buffer. The current
  [runtime](../../runtime/runtime.c) copies short results out of 128 bytes
  of scratch space and returns managed storage directly after growth.
* Keep application objects heap-backed. Returns, field stores, aliases,
  identity, mutable closure captures, interface dispatch, unknown native
  calls, exceptional exits and task or channel transfers prevent assuming
  a bounded lifetime. None is a reason to relocate an application object.
  The scalar writer has no throwing user path. This study does not establish
  general escape analysis or cover arbitrary callback or exception unwinding.
* Each focused run forces collection after a worker returns an escaped,
  quoted string longer than 1 KiB and the receiver changes. Mutation through
  a list alias must remain visible to the original and the nested serializer.
  Python validates the values. The [historical ABI probe](native/roots.c)
  collects inside the callback and after return at six lengths, 20 runs
  per mode. The [current native regression](../../tests/support/local_gc/roots.c)
  checks seven lengths including scratch boundaries and runs 20 times.
* Each service process uses two workers and receives ten warmups and 100
  sequential timed requests. Python checks every decoded report against
  200 independently constructed records. Timing includes response reads
  and excludes decoding. This is a loopback test without sustained load.

## Reproduction

Use Linux x86-64 glibc, Boehm, the project toolchain, Python 3 and the
service dependencies from tinox-central or a populated package cache.
Run from the root of this revision with a clean build environment and the
default Cargo target directory. The old checkout needs an explicit Cargo
profile matching today's ci settings. Both tools record binary and runtime
hashes, host metadata, dependency locks and individual samples.

```bash
set -eu
d=benchmarks/allocation_elimination
out=$(mktemp -d)
git fetch origin refs/pull/711/head
git worktree add --detach "$out/old" 5814fe3e4f175d42c3a3ca162ea2b1a377ba36ab
(cd "$out/old" && cargo --config 'profile.ci.inherits="release"' \
  --config profile.ci.lto=false --config profile.ci.codegen-units=16 \
  build --profile ci --bin tinox)
cargo build --profile ci --bin tinox
python3 "$d/profile.py" "$out/old" "$out/historical.json" --historical
python3 "$d/profile.py" . "$out/current.json"
cp -r "$d/native" "$out/native"
(
  cd "$out/native"
  for mode in '--release' '--debug' '--debug --checked'; do
    "$out/old/target/ci/tinox" build --force $mode Main.tnx -o app
    for i in {1..20}; do timeout 10 ./app; done
  done
)
cargo test --profile ci -p tinox --test local_gc local_collector_preserves_roots_and_reclaims_cycles_without_boehm
git worktree remove "$out/old"
echo "$out"
```
