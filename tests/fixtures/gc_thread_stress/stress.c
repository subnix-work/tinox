// Native side of the collector/thread stress fixture (#799). All sizes derive from SEED, so a failing
// run is replayed by its seed. Every check reports a lost or corrupted value instead of hiding it.
#include <errno.h>
#include <stdio.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include <runtime.h>

// splitmix64 of (SEED, which): independent, well-spread parameters per seed.
static uint64_t mix(uint64_t x) {
    x += 0x9E3779B97F4A7C15ULL;
    x = (x ^ (x >> 30)) * 0xBF58476D1CE4E5B9ULL;
    x = (x ^ (x >> 27)) * 0x94D049BB133111EBULL;
    return x ^ (x >> 31);
}
// Parameters: 0 blocked calls, 1 foreign threads, 2 rounds per foreign thread, 3 tasks per wave,
// 4 waves (each ends in a forced collection), 5 chain length per round.
int64_t stress_param(int64_t which) {
    static const int64_t lo[] = { 2, 2, 8, 8, 3, 1000 }, span[] = { 4, 5, 25, 25, 6, 2000 };
    if (which < 0 || which > 5) abort();
    const char* env = getenv("SEED");
    uint64_t seed = env ? strtoull(env, NULL, 10) : 1;
    return lo[which] + (int64_t)(mix(mix(seed) + (uint64_t)which) % (uint64_t)span[which]);
}

typedef struct Node { struct Node* next; int64_t value; } Node;

static Node* chain(int64_t n) {
    Node* head = NULL;
    for (int64_t i = 0; i < n; i++) {
        Node* node = tinox_alloc(sizeof(Node));
        node->next = head;
        node->value = i;
        head = node;
        char* junk = tinox_alloc(96); // garbage, so collections happen while the chain grows
        junk[0] = (char)i;
    }
    return head;
}

static int chain_ok(Node* head, int64_t n) {
    int64_t count = 0, sum = 0;
    for (Node* p = head; p; p = p->next) { count++; sum += p->value; }
    return count == n && sum == n * (n - 1) / 2;
}

// --- Repeated attach and detach on foreign threads that are created and exit -------------------------
typedef struct { int64_t rounds, length, verified, attach_errors; } Churn;

static void* churn_body(void* raw) {
    Churn* c = raw;
    for (int64_t r = 0; r < c->rounds; r++) {
        if (tinox_thread_attach() != 0) { c->attach_errors++; continue; }
        if (tinox_thread_attach() != 0) c->attach_errors++; // nested
        int64_t n = c->length + r % 97;
        Node* head = chain(n);
        tinox_thread_detach();
        if (chain_ok(head, n)) c->verified++;
        tinox_thread_detach();
    }
    return NULL;
}

// Starts `threads` foreign threads (each attaching and detaching `rounds` times) and joins them: the
// calling Tinox task is blocked in native code meanwhile. Returns verified rounds, or a negative
// count of attach errors.
int64_t stress_attach_churn(int64_t threads, int64_t rounds) {
    pthread_t t[16];
    Churn c[16];
    if (threads > 16) threads = 16;
    for (int64_t i = 0; i < threads; i++) {
        c[i] = (Churn){ rounds, stress_param(5), 0, 0 };
        if (pthread_create(&t[i], NULL, churn_body, &c[i]) != 0) return -1000;
    }
    int64_t verified = 0, errors = 0;
    for (int64_t i = 0; i < threads; i++) {
        pthread_join(t[i], NULL);
        verified += c[i].verified;
        errors += c[i].attach_errors;
    }
    return errors ? -errors : verified;
}

// --- A native call blocked across collections, holding live payloads ---------------------------------
static pthread_mutex_t gate_mu = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t gate_cv = PTHREAD_COND_INITIALIZER;
static int gate_open;
static int64_t blocked;

static uint64_t checksum(const char* s) {
    uint64_t h = 1469598103934665603ULL;
    for (; *s; s++) h = (h ^ (unsigned char)*s) * 1099511628211ULL;
    return h;
}

// Blocks until stress_open_gate(). Holds the borrowed `payload` and a chain allocated here, both only
// reachable from this blocked thread's stack and registers; returns 1 when both survived intact.
int64_t stress_block_until_gate(const char* payload) {
    uint64_t before = checksum(payload);
    Node* volatile head = chain(500);
    pthread_mutex_lock(&gate_mu);
    blocked++;
    while (!gate_open) pthread_cond_wait(&gate_cv, &gate_mu);
    blocked--;
    pthread_mutex_unlock(&gate_mu);
    return checksum(payload) == before && chain_ok(head, 500) ? 1 : 0;
}

int64_t stress_blocked(void) {
    pthread_mutex_lock(&gate_mu);
    int64_t n = blocked;
    pthread_mutex_unlock(&gate_mu);
    return n;
}

void stress_open_gate(void) {
    pthread_mutex_lock(&gate_mu);
    gate_open = 1;
    pthread_cond_broadcast(&gate_cv);
    pthread_mutex_unlock(&gate_mu);
}

// Threads of this process (the Threads: line of /proc/self/status).
int64_t stress_threads(void) {
    int64_t n = 0;
    char path[64];
    FILE* f = fopen("/proc/self/status", "r");
    if (!f) return -1;
    while (fgets(path, sizeof path, f))
        if (!strncmp(path, "Threads:", 8)) { n = strtoll(path + 8, NULL, 10); break; }
    fclose(f);
    return n;
}

// Sleeps the calling thread (a bounded wait for teardown), restarting on EINTR.
void stress_sleep_ms(int64_t ms) {
    struct timespec ts = { ms / 1000, (ms % 1000) * 1000000L };
    while (nanosleep(&ts, &ts) == -1 && errno == EINTR) {}
}
