/*
 * Observe one private diagnostic process on Apple silicon. Only the separately
 * launched site campaign loads this library. No worker text is patched and no
 * timing or workspace observation is taken from this instrumented process.
 *
 * The observer owns a Mach port in this process. The task's debug state seeds
 * subsequently created threads (including the probe's explicit pthread).
 * The launch thread is armed separately. A mandatory known-count test checks
 * both paths before collecting evidence. The diagnostic has a single caller
 * at a time. Refuse interleaved traps instead of silently losing a count.
 */
#include <fcntl.h>
#include <mach/arm/thread_status.h>
#include <mach/exc.h>
#include <mach/mach.h>
#include <mach-o/dyld.h>
#include <mach-o/getsect.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <unistd.h>

enum { SLOTS = 6 };
/* ESR_EL1.EC for a hardware breakpoint and a software step from EL0. */
enum { BREAKPOINT_EL0 = 0x30, STEP_EL0 = 0x32 };
struct page {
    uint64_t magic, count;
    struct {
        uint64_t address, hits;
    } sites[SLOTS];
    uint64_t armed;
};
_Static_assert(sizeof(struct page) == 120, "site counter protocol size");

static struct page *control;
static mach_port_t receiver;
static arm_debug_state64_t points;
static size_t slots;

static void require(int condition) {
    if (!condition) {
        _exit(75);
    }
}

static void set_points(thread_t thread, arm_debug_state64_t *state) {
    require(thread_set_state(thread, ARM_DEBUG_STATE64, (thread_state_t)state,
                             ARM_DEBUG_STATE64_COUNT) == KERN_SUCCESS);
}

/* EXCEPTION_DEFAULT, with the exact exception_raise request of mach/exc.h.
 * There are always two 32-bit codes. Fetch the full 64-bit PC from the stopped
 * thread rather than truncating it through the second code. Keep its send
 * right until single step has finished so its name cannot be recycled. */
static boolean_t count_hit(mach_msg_header_t *in, mach_msg_header_t *out) {
    static thread_t stepping = MACH_PORT_NULL;
    static size_t site;
    const __Request__exception_raise_t *request = (const void *)in;
    require(in->msgh_id == 2401 && in->msgh_size == sizeof(*request) &&
            in->msgh_local_port == receiver && (in->msgh_bits & MACH_MSGH_BITS_COMPLEX) &&
            request->msgh_body.msgh_descriptor_count == 2 && request->codeCnt == 2 &&
            request->exception == EXC_BREAKPOINT &&
            request->thread.type == MACH_MSG_PORT_DESCRIPTOR &&
            request->task.type == MACH_MSG_PORT_DESCRIPTOR &&
            request->task.name == mach_task_self());
    thread_t thread = request->thread.name;
    require(mach_port_deallocate(mach_task_self(), request->task.name) == KERN_SUCCESS);
    arm_thread_state64_t state;
    mach_msg_type_number_t words = ARM_THREAD_STATE64_COUNT;
    require(thread_get_state(thread, ARM_THREAD_STATE64, (thread_state_t)&state,
                             &words) == KERN_SUCCESS && words == ARM_THREAD_STATE64_COUNT);
    uintptr_t pc = arm_thread_state64_get_pc(state);
    arm_exception_state64_t exception;
    words = ARM_EXCEPTION_STATE64_COUNT;
    require(thread_get_state(thread, ARM_EXCEPTION_STATE64, (thread_state_t)&exception,
                             &words) == KERN_SUCCESS && words == ARM_EXCEPTION_STATE64_COUNT);
    uint32_t reason = exception.__esr >> 26;
    if (stepping == MACH_PORT_NULL) {
        require(reason == BREAKPOINT_EL0);
        for (site = 0; site < slots && points.__bvr[site] != pc; ++site) {}
        require(site < slots);
        stepping = thread;
        /* MDSCR_EL1.SS. Retire the original instruction with all breakpoints
         * off and restore them before its successor executes. */
        arm_debug_state64_t step = { .__mdscr_el1 = 1 };
        set_points(thread, &step);
    } else {
        require(thread == stepping && reason == STEP_EL0 && control->sites[site].hits != UINT64_MAX);
        /* Only fall-through instructions are supported. A separate control
         * exercises this refusal with a taken branch and no credited hit. */
        if (pc != points.__bvr[site] + 4) {
            _exit(76);
        }
        set_points(thread, &points);
        ++control->sites[site].hits;
        require(mach_port_deallocate(mach_task_self(), stepping) == KERN_SUCCESS);
        require(mach_port_deallocate(mach_task_self(), thread) == KERN_SUCCESS);
        stepping = MACH_PORT_NULL;
    }
    mig_reply_setup(in, out);
    __Reply__exception_raise_t *reply = (void *)out;
    reply->Head.msgh_size = sizeof(*reply);
    reply->NDR = NDR_record;
    reply->RetCode = KERN_SUCCESS;
    return TRUE;
}

static void *serve(void *unused) {
    (void)unused;
    mach_msg_server(count_hit, 4096, receiver, 0);
    _exit(75);
}

static void load_page(void) {
    const char *path = getenv("SITE_COUNTER_FILE");
    require(path && path[0] == '/');
    int fd = open(path, O_RDWR | O_CLOEXEC | O_NOFOLLOW);
    struct stat info;
    require(fd >= 0 && fstat(fd, &info) == 0 && S_ISREG(info.st_mode) &&
            info.st_nlink == 1 && info.st_uid == geteuid() && (info.st_mode & 0777) == 0600 &&
            info.st_size == getpagesize());
    control = mmap(NULL, info.st_size, PROT_READ | PROT_WRITE, MAP_SHARED, fd, 0);
    require(control != MAP_FAILED && close(fd) == 0);
    slots = control->count;
    require(control->magic == UINT64_C(0x31455449534c5250) && slots && slots <= SLOTS);
    for (size_t i = 16 + 16 * slots; i < (size_t)info.st_size; ++i) {
        require(((const unsigned char *)control)[i] == 0);
    }
    const struct mach_header_64 *header = (const void *)_dyld_get_image_header(0);
    unsigned long length;
    uintptr_t text = (uintptr_t)getsectiondata(header, "__TEXT", "__text", &length);
    intptr_t slide = _dyld_get_image_vmaddr_slide(0);
    require(text && slide >= 0 && length >= 4);
    for (size_t i = 0; i < slots; ++i) {
        uintptr_t address = control->sites[i].address;
        require(!control->sites[i].hits && !(address & 3) && address <= UINTPTR_MAX - slide);
        uintptr_t pc = address + slide;
        require(pc >= text && pc - text <= length - 4);
        for (size_t j = 0; j < i; ++j) {
            require(points.__bvr[j] != pc);
        }
        points.__bvr[i] = pc;
        /* DBGBCR_EL1: select all four instruction bytes, user mode, enable. */
        points.__bcr[i] = (15u << 5) | (2u << 1) | 1u;
    }
}

__attribute__((constructor)) static void install(void) {
    const char *program = getprogname();
    /* The separately built charged workers supply the registration path.
     * Only their dedicated count runs receive an observer and control page. */
    require(program && (!strcmp(program, "canonical_resource_probe") ||
                        !strcmp(program, "canonical_registration") ||
                        !strcmp(program, "release-accel-resource_contract") ||
                        !strcmp(program, "release-portable-resource_contract") ||
                        !strcmp(program, "site_counter_test")));
    load_page();
    task_t task = mach_task_self();
    require(mach_port_allocate(task, MACH_PORT_RIGHT_RECEIVE, &receiver) == KERN_SUCCESS);
    require(mach_port_insert_right(task, receiver, receiver, MACH_MSG_TYPE_MAKE_SEND) == KERN_SUCCESS);
    pthread_t server;
    require(pthread_create(&server, NULL, serve, NULL) == 0);
    require(task_set_exception_ports(task, EXC_MASK_BREAKPOINT, receiver, EXCEPTION_DEFAULT,
                                     ARM_THREAD_STATE64) == KERN_SUCCESS);
    require(task_set_state(task, ARM_DEBUG_STATE64, (thread_state_t)&points,
                           ARM_DEBUG_STATE64_COUNT) == KERN_SUCCESS);
    set_points(pthread_mach_thread_np(pthread_self()), &points);
    control->armed = 1;
}
