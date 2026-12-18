// Native root kinds for the collector root audit (#795, docs/gc-roots.md). Every payload is a
// managed int64 array filled from a Park-Miller sequence; the harness computes the expected sums
// independently. After each forced collection `scrub` reallocates and overwrites freed memory, so
// an object reclaimed by mistake cannot keep its old contents by accident.
#include <errno.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include "runtime.h"

extern void gcCollect(void);
extern int64_t gcStat(int64_t kind);
extern void gcroot_lib_set(int i, void* p);
extern void gcroot_lib_tls_set(int i, void* p);

#define MOD 1000000007LL
#define PROBE_OBJECTS 16
#define PROBE_OBJECT_BYTES (4 << 20)

static int64_t next(int64_t s) { return (s * 16807) % 2147483647; }

static int64_t* payload(int64_t seed, int64_t n) {
    int64_t* a = tinox_alloc((size_t)n * sizeof(int64_t));
    int64_t s = seed;
    for (int64_t i = 0; i < n; i++) { s = next(s); a[i] = s; }
    return a;
}

static int64_t sum(const int64_t* a, int64_t n) {
    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) total = (total + a[i]) % MOD;
    return total;
}

// Reuse freed memory of every small size class and some large blocks, writing a pattern into it.
void gcroots_scrub(void) {
    for (int round = 0; round < 4; round++) {
        for (size_t size = 16; size <= 4096; size *= 2)
            for (int i = 0; i < 256; i++) memset(tinox_alloc(size), 0xA5, size);
        for (int i = 0; i < 8; i++) memset(tinox_alloc(256 << 10), 0xA5, 256 << 10);
    }
}

static void collect_and_scrub(void) {
    gcCollect();
    gcroots_scrub();
    gcCollect();
}

// Overwrite dead stack below the caller so stale copies of a pointer do not act as roots.
__attribute__((noinline)) static void clear_stack(void) {
    volatile char area[64 << 10];
    memset((char*)area, 0, sizeof(area));
}

// --- supported kinds ------------------------------------------------------------------------

static int64_t* global_slot;

int64_t gcroots_native_global(int64_t seed, int64_t n) {
    global_slot = payload(seed, n);
    clear_stack();
    collect_and_scrub();
    int64_t s = sum(global_slot, n);
    global_slot = NULL;
    return s;
}

// The pointer lives in a register (or its spill slot) across the collection.
__attribute__((noinline)) int64_t gcroots_native_register(int64_t seed, int64_t n) {
    int64_t* p = payload(seed, n);
    __asm__ volatile("" : "+r"(p));
    collect_and_scrub();
    __asm__ volatile("" : "+r"(p));
    return sum(p, n);
}

// Attached foreign thread: payload only in _Thread_local storage or only on its stack, while the
// main thread collects and the thread is blocked in read().
static _Thread_local int64_t* tls_slot;
struct attached { int64_t seed, n, use_tls, result; int ready[2], go[2]; };

static void xfer(int fd, int send) {
    char b = 'x';
    ssize_t rc;
    do { rc = send ? write(fd, &b, 1) : read(fd, &b, 1); } while (rc < 0 && errno == EINTR);
    if (rc != 1) abort();
}

__attribute__((noinline)) static int64_t attached_body(struct attached* a) {
    int64_t* local = NULL;
    if (a->use_tls) tls_slot = payload(a->seed, a->n);
    else local = payload(a->seed, a->n);
    __asm__ volatile("" : "+r"(local));
    clear_stack();
    xfer(a->ready[1], 1);
    xfer(a->go[0], 0); // blocked here while the main thread collects
    int64_t s = a->use_tls ? sum(tls_slot, a->n) : sum(local, a->n);
    tls_slot = NULL;
    return s;
}

static void* attached_thread(void* arg) {
    struct attached* a = arg;
    if (tinox_thread_attach() != 0) abort();
    a->result = attached_body(a);
    tinox_thread_detach();
    return NULL;
}

int64_t gcroots_attached(int64_t seed, int64_t n, int64_t use_tls) {
    struct attached a = { .seed = seed, .n = n, .use_tls = use_tls, .result = -1 };
    if (pipe(a.ready) || pipe(a.go)) abort();
    pthread_t t;
    if (pthread_create(&t, NULL, attached_thread, &a)) abort();
    xfer(a.ready[0], 0);
    collect_and_scrub();
    xfer(a.go[1], 1);
    pthread_join(t, NULL);
    close(a.ready[0]); close(a.ready[1]); close(a.go[0]); close(a.go[1]);
    return a.result;
}

// --- probes: which native locations act as roots ------------------------------------------
// A probe stores PROBE_OBJECTS objects of PROBE_OBJECT_BYTES only in one location (kind 0
// malloc'd memory, 1 XOR-hidden pointers, 2 a shared library's global, 3 nowhere = control,
// 4 the executable's TLS, 5 a shared library's TLS) and reports "<retained> <intact>":
// retained = objects the collection kept live (gcStat 9, the bytes kept by the last collection,
// so other frees between the two measurements can lower it); intact = for a location the fixture
// can read back (2, 4, 5), how many objects survive a further collection and scrub with their
// pattern, else -1. A conservative collector may keep a stray object alive through a stale
// register or stack word, so one object proves nothing; 16 make the split clear. gc_roots.rs:
// rooted = all 16 intact; for unreadable locations not rooted = fewer than half retained.
// The stash for kinds 0-3 runs on a thread that is joined before the
// measurement (gcroots_stash_joined), so no register or stack copy of the pointers outlives it.

// Volatile: the probes only write these, and the stores must not be optimized away.
static void* volatile* volatile malloc_box;
static volatile uintptr_t hidden_slots[PROBE_OBJECTS];
static _Thread_local void* volatile tls_slots[PROBE_OBJECTS];

static const char* probe_result(int64_t retained, int64_t ok) {
    char* out = tinox_alloc(48);
    snprintf(out, 48, "%lld %lld", (long long)retained, (long long)ok);
    return out;
}

int64_t gcroots_probe_objects(void) { return PROBE_OBJECTS; }
int64_t gcroots_probe_object_bytes(void) { return PROBE_OBJECT_BYTES; }

int64_t gcroots_live_after_collect(void) {
    gcCollect();
    return gcStat(9);
}

// Reads a stashed object back from its location (kinds 2, 4, 5); NULL for the other kinds.
extern void* gcroot_lib_get(int i);
extern void* gcroot_lib_tls_get(int i);
static void* stashed(int64_t kind, int i) {
    if (kind == 2) return gcroot_lib_get(i);
    if (kind == 4) return tls_slots[i];
    if (kind == 5) return gcroot_lib_tls_get(i);
    return NULL;
}

// Objects of a rooted location whose 0x5A pattern survived (first, middle and last word).
static int64_t intact(int64_t kind) {
    int64_t n = 0;
    for (int i = 0; i < PROBE_OBJECTS; i++) {
        const unsigned char* p = stashed(kind, i);
        if (p && p[0] == 0x5A && p[PROBE_OBJECT_BYTES / 2] == 0x5A && p[PROBE_OBJECT_BYTES - 1] == 0x5A) n++;
    }
    return n;
}

// Locations the fixture can read back (kinds 2, 4, 5) are checked directly: collect and scrub once
// more, then count intact objects. Both collectors must root them, so a premature free shows up
// as lost data (or a crash), independent of the live-byte count, which other frees between the two
// measurements can lower. -1 = the location cannot be read (kinds 0, 1, 3).
static int64_t verify_if_rooted(int64_t kind, int64_t retained) {
    (void)retained;
    if (kind != 2 && kind != 4 && kind != 5) return -1;
    collect_and_scrub();
    return intact(kind);
}

__attribute__((noinline)) static void stash_one(int64_t kind, int i) {
    void* p = tinox_alloc(PROBE_OBJECT_BYTES);
    memset(p, 0x5A, PROBE_OBJECT_BYTES);
    switch (kind) {
    case 0: malloc_box[i] = p; break;
    case 1: hidden_slots[i] = (uintptr_t)p ^ (uintptr_t)0x5555555555555555ULL; break;
    case 2: gcroot_lib_set(i, p); break;
    case 3: break; // control: referenced from nowhere
    case 4: tls_slots[i] = p; break;
    case 5: gcroot_lib_tls_set(i, p); break;
    default: abort();
    }
}

int64_t gcroots_stash(int64_t kind) {
    if (kind == 0) malloc_box = calloc(PROBE_OBJECTS, sizeof(void*));
    if (kind == 0 && !malloc_box) abort();
    for (int i = 0; i < PROBE_OBJECTS; i++) stash_one(kind, i);
    clear_stack();
    return 0;
}

// Stashes on a thread of its own that attaches, stores the objects, clears its stack, detaches
// and exits; the caller joins it, so no stack, register or pending-allocation state of that
// thread is left when the next collection measures (a Tinox task's thread may still be
// registered with the collector after `await` has returned).
static void* stash_thread(void* arg) {
    int64_t kind = *(int64_t*)arg;
    if (tinox_thread_attach() != 0) abort();
    gcroots_stash(kind);
    tinox_thread_detach();
    return NULL;
}

void gcroots_stash_joined(int64_t kind) {
    pthread_t t;
    if (pthread_create(&t, NULL, stash_thread, &kind)) abort();
    pthread_join(t, NULL);
}

// Threads of this process (/proc/self/status). `await` returns once a task's result is set, which
// can be before its thread has exited and left the collector.
int64_t gcroots_thread_count(void) {
    FILE* f = fopen("/proc/self/status", "r");
    if (!f) abort();
    char line[256];
    long threads = -1;
    while (fgets(line, sizeof line, f))
        if (sscanf(line, "Threads: %ld", &threads) == 1) break;
    fclose(f);
    if (threads < 1) abort();
    return threads;
}

// Waits (up to 5 s) until no more than `threads` threads remain; aborts visibly otherwise.
void gcroots_await_threads(int64_t threads) {
    for (int i = 0; i < 5000 && gcroots_thread_count() > threads; i++) usleep(1000);
    if (gcroots_thread_count() > threads) {
        fprintf(stderr, "gc_roots: a task thread did not exit\n");
        abort();
    }
}

int64_t gcroots_verify(int64_t kind, int64_t retained) {
    return verify_if_rooted(kind, retained);
}

void gcroots_unstash(int64_t kind) {
    for (int i = 0; i < PROBE_OBJECTS; i++) {
        if (kind == 1) hidden_slots[i] = 0;
        if (kind == 2) gcroot_lib_set(i, NULL);
    }
    if (kind == 0) { free((void*)malloc_box); malloc_box = NULL; }
}


// Thread-local probes: an attached thread stores the objects in its own TLS (the executable's for
// kind 4, the shared library's for kind 5) and stays blocked while the main thread collects. On a
// thread glibc created, static TLS lies inside the reported stack block; on the main thread it does
// not, hence gcroots_main_tls_probe.
struct tls_probe { int64_t kind, retained, intact; int ready[2], go[2]; };

static void* tls_probe_thread(void* arg) {
    struct tls_probe* p = arg;
    if (tinox_thread_attach() != 0) abort();
    for (int i = 0; i < PROBE_OBJECTS; i++) stash_one(p->kind, i);
    clear_stack();
    xfer(p->ready[1], 1);
    xfer(p->go[0], 0);
    p->intact = intact(p->kind);
    for (int i = 0; i < PROBE_OBJECTS; i++) {
        tls_slots[i] = NULL;
        gcroot_lib_tls_set(i, NULL);
    }
    tinox_thread_detach();
    return NULL;
}

// "<retained> <intact>": objects kept live by the collection while the thread holds them in TLS,
// and how many of them are intact after a further collection and scrub (-1 = not rooted).
const char* gcroots_tls_probe(int64_t kind) {
    struct tls_probe p = { .kind = kind };
    if (pipe(p.ready) || pipe(p.go)) abort();
    int64_t before = gcroots_live_after_collect();
    pthread_t t;
    if (pthread_create(&t, NULL, tls_probe_thread, &p)) abort();
    xfer(p.ready[0], 0);
    int64_t after = gcroots_live_after_collect();
    p.retained = (after - before + PROBE_OBJECT_BYTES / 2) / PROBE_OBJECT_BYTES;
    collect_and_scrub();
    xfer(p.go[1], 1);
    pthread_join(t, NULL);
    close(p.ready[0]); close(p.ready[1]); close(p.go[0]); close(p.go[1]);
    return probe_result(p.retained, p.intact);
}

// The main thread's static TLS: the executable's (kind 4) or a shared library's (kind 5) block.
__attribute__((noinline)) static void main_tls_stash(int64_t kind) {
    for (int i = 0; i < PROBE_OBJECTS; i++) stash_one(kind, i);
}

const char* gcroots_main_tls_probe(int64_t kind) {
    int64_t before = gcroots_live_after_collect();
    main_tls_stash(kind);
    clear_stack();
    int64_t after = gcroots_live_after_collect();
    int64_t retained = (after - before + PROBE_OBJECT_BYTES / 2) / PROBE_OBJECT_BYTES;
    int64_t ok = verify_if_rooted(kind, retained);
    for (int i = 0; i < PROBE_OBJECTS; i++) {
        tls_slots[i] = NULL;
        gcroot_lib_tls_set(i, NULL);
    }
    return probe_result(retained, ok);
}
