// Built as a shared library by the harness (#795): managed pointers stored only in a global or in
// thread-local storage of a shared object. Volatile, so the stores cannot be optimized away.
static void* volatile lib_slots[16];
static __thread void* volatile lib_tls_slots[16];
void gcroot_lib_set(int i, void* p) { lib_slots[i] = p; }
void gcroot_lib_tls_set(int i, void* p) { lib_tls_slots[i] = p; }
void* gcroot_lib_get(int i) { return lib_slots[i]; }
void* gcroot_lib_tls_get(int i) { return lib_tls_slots[i]; }
