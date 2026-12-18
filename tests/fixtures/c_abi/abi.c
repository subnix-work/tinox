// C side of the C ABI compatibility fixture (#800, docs/c-abi.md). The c_abi test compiles this file
// with its own C compiler invocation (strict warnings, runtime.h on the include path) and links the
// object through `[native] objects`, so nothing here depends on how Tinox builds native sources.
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "runtime.h"

#if TINOX_ABI_VERSION != 1
#error "this fixture is written for Tinox C ABI 1"
#endif

// --- ABI version: header and linked runtime agree -------------------------------------------------
int64_t abi_header_version(void) { return TINOX_ABI_VERSION; }
int64_t abi_runtime_version(void) { return tinox_abi_version(); }

// --- Scalar width and signedness ------------------------------------------------------------------
// Arguments: C widens what it receives, so a missing sign or zero extension shows as a wrong value.
int64_t abi_widen_i8(int8_t v) { return v; }
int64_t abi_widen_u8(uint8_t v) { return v; }
int64_t abi_widen_i16(int16_t v) { return v; }
int64_t abi_widen_u16(uint16_t v) { return v; }
int64_t abi_widen_i32(int32_t v) { return v; }
int64_t abi_widen_u32(uint32_t v) { return v; }
int64_t abi_widen_bool(bool v) { return v ? 1 : 0; }
int64_t abi_widen_char(uint32_t v) { return v; }
// Returns: Tinox widens what C returns.
int8_t abi_ret_i8(void) { return -1; }
uint8_t abi_ret_u8(void) { return 255; }
int16_t abi_ret_i16(void) { return -32768; }
uint16_t abi_ret_u16(void) { return 65535; }
int32_t abi_ret_i32(void) { return INT32_MIN; }
uint32_t abi_ret_u32(void) { return UINT32_MAX; }
bool abi_ret_bool(void) { return true; }
uint32_t abi_ret_char(void) { return 0x1F600; }
// Full width and floating point, mixed with integers so register assignment is exercised.
int64_t abi_i64_min(int64_t v) { return v == INT64_MIN ? 1 : 0; }
uint64_t abi_u64_max(void) { return UINT64_MAX; }
uint64_t abi_u64_half(uint64_t v) { return v / 2; }
float abi_f32_scale(float x, int32_t by) { return x * (float)by; }
double abi_mixed(int8_t a, double b, uint16_t c, float d, int64_t e, bool f) {
    return (double)a + b + (double)c + (double)d + (double)e + (f ? 0.5 : 0.0);
}

// --- Strings: borrowed in, adopted out, retained in static data -----------------------------------
// A String argument is borrowed for the call: copy it before the call returns.
int64_t abi_utf8_bytes(const char* s) { return (int64_t)strlen(s); }
// A returned string is adopted without a copy: static, or allocated with tinox_alloc.
const char* abi_static_text(void) { return "static text"; }
char* abi_copy(const char* s) {
    size_t n = strlen(s) + 1;
    char* out = tinox_alloc(n);
    memcpy(out, s, n);
    return out;
}
// A Tinox heap object may be retained in static data of the linked executable (both collectors
// scan it); never only in malloc memory or a shared library's data.
static char* retained;
void abi_retain(const char* s) { retained = abi_copy(s); }
char* abi_retained(void) { return retained; }
// Heap helpers of runtime.h.
int64_t abi_concat_length(const char* a, const char* b) { return tinox_string_length(tinox_string_concat(a, b)); }

// --- Foreign threads --------------------------------------------------------------------------------
// A C-created thread attaches, builds a linked chain of Tinox heap blocks reachable only from its
// stack while allocating enough garbage to force collections, checks the chain, and detaches.
typedef struct Node { struct Node* next; int64_t value; } Node;
typedef struct { int64_t links, garbage, attach, sum; } Work;

static void* abi_foreign_body(void* raw) {
    Work* w = raw;
    w->attach = tinox_thread_attach();
    Node* head = NULL;
    for (int64_t i = 0; i < w->links; i++) {
        Node* n = tinox_alloc(sizeof(Node));
        n->next = head;
        n->value = i;
        head = n;
        for (int64_t g = 0; g < w->garbage; g++) {
            char* junk = tinox_alloc(64);
            junk[0] = (char)g;
        }
    }
    for (Node* n = head; n; n = n->next) w->sum += n->value;
    tinox_thread_detach();
    return NULL;
}

// Returns attach status * 1e12 + checksum, or -1 when the thread could not be created. The caller
// (a Tinox thread) blocks in pthread_join meanwhile, as any blocking native call may.
int64_t abi_foreign_thread(int64_t links, int64_t garbage) {
    Work w = { links, garbage, -9, 0 };
    pthread_t t;
    if (pthread_create(&t, NULL, abi_foreign_body, &w) != 0) return -1;
    pthread_join(t, NULL);
    return w.attach * 1000000000000LL + w.sum;
}

// Attaching a thread the runtime already knows (the main thread) reports 1 and nests.
int64_t abi_attach_known(void) {
    int64_t first = tinox_thread_attach();
    tinox_thread_detach();
    return first;
}
