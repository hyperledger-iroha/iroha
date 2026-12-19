/* Native thread CPU time and local symbol lookup for the two-image benchmark. */
#define _POSIX_C_SOURCE 200809L
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <time.h>

uint64_t cpu_ns(void) {
    struct timespec value;
    if (clock_gettime(CLOCK_THREAD_CPUTIME_ID, &value) != 0) {
        perror("clock_gettime");
        abort();
    }
    return (uint64_t)value.tv_sec * 1000000000u + (uint64_t)value.tv_nsec;
}

void *open_verifier(const char *path) {
    void *handle = dlopen(path, RTLD_LOCAL | RTLD_NOW);
    void *symbol = handle ? dlsym(handle, "verify_distinct") : NULL;
    if (!symbol) {
        fprintf(stderr, "%s: %s\n", path, dlerror());
        abort();
    }
    /* The driver keeps the image loaded until this process exits. */
    return symbol;
}
