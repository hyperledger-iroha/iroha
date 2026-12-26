/* Exercise all slots on adjacent instructions, including repeated calls and
 * the first call of a fresh pthread. The driver checks the exact counts. */
#include <inttypes.h>
#include <mach-o/dyld.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

extern int counted(void);
__asm__(".text\n.p2align 2\n.globl _counted\n_counted:\n"
        "mov w0, #1\n"
        "add w0, w0, #1\n"
        "add w0, w0, #1\n"
        "add w0, w0, #1\n"
        "add w0, w0, #1\n"
        "add w0, w0, #1\n"
        /* The seventh site is used only by the non-fall-through control. */
        "b 1f\n"
        "nop\n"
        "1:\n"
        "ret\n");

static void *exercise(void *unused) {
    (void)unused;
    for (int i = 0; i < 7; ++i) {
        if (counted() != 6) abort();
    }
    return NULL;
}

int main(void) {
    if (!getenv("SITE_COUNTER_FILE")) {
        printf("%" PRIxPTR "\n", (uintptr_t)&counted - _dyld_get_image_vmaddr_slide(0));
        return 0;
    }
    pthread_t thread;
    if (counted() != 6 || pthread_create(&thread, NULL, exercise, NULL)) return 1;
    return pthread_join(thread, NULL) || counted() != 6;
}
