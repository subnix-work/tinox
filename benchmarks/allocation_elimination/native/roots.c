// Historical #711 ABI only. The generated writer can borrow the opaque
// handle for one call. Force a collection while it holds a grown buffer.
#include <stdint.h>
#include <string.h>

extern char *tinox_json_with_local_builder(int64_t *, void (*)(int64_t *, char *));
extern void jsonBuilderAddString(char *, const char *, const char *);
extern void gcCollect(void);

static void write_field(int64_t *length, char *handle) {
    char value[1025];
    memset(value, 'x', *length);
    value[*length] = 0;
    jsonBuilderAddString(handle, "v", value);
    gcCollect();
}

int64_t probe_header(void) {
    int64_t lengths[] = {0, 245, 248, 249, 256, 1024};
    char *results[sizeof(lengths) / sizeof(*lengths)];
    for (size_t i = 0; i < sizeof(results) / sizeof(*results); ++i)
        results[i] = tinox_json_with_local_builder(&lengths[i], write_field);
    gcCollect();
    for (size_t i = 0; i < sizeof(results) / sizeof(*results); ++i) {
        const char *result = results[i];
        if (!result || strncmp(result, "{\"v\":\"", 6) ||
            strspn(result + 6, "x") != (size_t)lengths[i] ||
            strcmp(result + 6 + lengths[i], "\"}")) return 0;
    }
    return 1;
}
