/* Owned Linux-only KCMP_VM fixture. No Rust allocator runs in a shared mm.
 * CLONE_VFORK uses a separate stack; the parent is suspended until child exit.
 * stdin EOF releases the owned child; the parent always reaps it. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/kcmp.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <unistd.h>

_Static_assert(KCMP_VM == 1 && KCMP_FILES == 2 && KCMP_FS == 3,
    "native kcmp UAPI must match the narrow Rust syscall boundary");

static pid_t owner;
static const size_t stack_size = 65536;
static void *candidate_mapping;
static int thread_ready[2];
static int split_filesystem;

static void fail(const char *what) { perror(what); exit(1); }

static void map_candidate(const char *path) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) fail("open candidate");
    void *mapping = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    if (mapping == MAP_FAILED) fail("mmap candidate");
    candidate_mapping = mapping;
    if (close(fd)) fail("close candidate");
}

static int child_ready(void *unused) {
    (void)unused;
    /* Direct syscalls avoid libc shared-mm state and exit_group. */
    if (syscall(SYS_prctl, PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0) != 0)
        syscall(SYS_exit, 2);
    if ((pid_t)syscall(SYS_getppid) != owner) syscall(SYS_exit, 3);
    syscall(SYS_alarm, 35);
    char line[96];
    int length = snprintf(line, sizeof(line), "READY %ld %ld\n",
        (long)owner, (long)syscall(SYS_getpid));
    if (length <= 0 || (size_t)length >= sizeof(line) ||
        syscall(SYS_write, STDOUT_FILENO, line, (size_t)length) != length)
        syscall(SYS_exit, 4);
    for (;;) {
        char byte;
        long result;
        do { result = syscall(SYS_read, STDIN_FILENO, &byte, 1); }
        while (result < 0 && errno == EINTR);
        if (result == 0) syscall(SYS_exit, 0);
        if (result != 1 || byte != 'r') syscall(SYS_exit, 5);
        /* Replace only our owned candidate range. A strict map seal must fail. */
        long replacement = syscall(SYS_mmap, candidate_mapping, 4096, PROT_READ,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
        if ((void *)replacement != candidate_mapping) syscall(SYS_exit, 9);
        if (syscall(SYS_write, STDOUT_FILENO, "REMAPPED\n", 9) != 9)
            syscall(SYS_exit, 10);
    }
    return 5;
}

static int thread_wait(void *split) {
    char ready = 'R';
    if (split != NULL && syscall(SYS_unshare, CLONE_FS) != 0) ready = 'E';
    if (syscall(SYS_write, thread_ready[1], &ready, 1) != 1)
        syscall(SYS_exit_group, 11);
    for (;;) syscall(SYS_pause);
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 3) return 64;
    alarm(40);
    if (!strcmp(argv[1], "exec-child")) {
        owner = getppid();
        map_candidate(argv[2]);
        return child_ready(NULL);
    }
    owner = getpid();
    map_candidate(argv[2]);
    split_filesystem = !strcmp(argv[1], "split-fs-threads");
    if (!strcmp(argv[1], "threads") || !strcmp(argv[1], "large-threads") || split_filesystem) {
        if (pipe2(thread_ready, O_CLOEXEC)) fail("thread ready pipe");
        pid_t last = 0;
        int count = !strcmp(argv[1], "large-threads") ? 128 : 8;
        for (int index = 0; index < count; ++index) {
            void *stack = mmap(NULL, stack_size, PROT_READ | PROT_WRITE,
                MAP_PRIVATE | MAP_ANONYMOUS | MAP_STACK, -1, 0);
            if (stack == MAP_FAILED) fail("thread stack");
            last = clone(thread_wait, (char *)stack + stack_size,
                CLONE_VM | CLONE_THREAD | CLONE_SIGHAND | CLONE_FILES | CLONE_FS,
                split_filesystem && index == count - 1 ? &split_filesystem : NULL);
            if (last < 0) fail("thread clone");
        }
        for (int index = 0; index < count; ++index) {
            char ready;
            ssize_t result;
            do { result = read(thread_ready[0], &ready, 1); } while (result < 0 && errno == EINTR);
            if (result != 1 || ready != 'R') fail("thread filesystem readiness");
        }
        if (close(thread_ready[0]) || close(thread_ready[1])) fail("close thread ready pipe");
        printf("READY %ld %ld\n", (long)owner, (long)last);
        if (fflush(stdout)) fail("thread ready");
        char byte;
        ssize_t result;
        do { result = read(STDIN_FILENO, &byte, 1); } while (result < 0 && errno == EINTR);
        return result == 0 ? 0 : 6;
    }
    pid_t child;
    void *stack = MAP_FAILED;
    if (!strcmp(argv[1], "clone") || !strcmp(argv[1], "vfork") ||
        !strcmp(argv[1], "clone-shared-fs") || !strcmp(argv[1], "clone-split-fs")) {
        stack = mmap(NULL, stack_size, PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_STACK, -1, 0);
        if (stack == MAP_FAILED) fail("clone stack");
        int flags = CLONE_VM | SIGCHLD;
        if (!strcmp(argv[1], "vfork")) flags |= CLONE_VFORK;
        if (!strcmp(argv[1], "clone-shared-fs")) flags |= CLONE_FS;
        child = clone(child_ready, (char *)stack + stack_size, flags, NULL);
    } else if (!strcmp(argv[1], "fork") || !strcmp(argv[1], "exec")) {
        child = fork();
        if (child == 0) {
            if (!strcmp(argv[1], "exec")) {
                execl(argv[0], argv[0], "exec-child", argv[2], (char *)NULL);
                _exit(7);
            }
            return child_ready(NULL);
        }
    } else return 64;
    if (child < 0) fail("create child");
    int status;
    pid_t waited;
    do { waited = waitpid(child, &status, 0); } while (waited < 0 && errno == EINTR);
    if (waited != child) fail("wait owned child");
    if (stack != MAP_FAILED && munmap(stack, stack_size)) fail("release clone stack");
    return WIFEXITED(status) && WEXITSTATUS(status) == 0 ? 0 : 8;
}
