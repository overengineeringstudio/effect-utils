/* Owned Linux-only KCMP_VM fixture. No Rust allocator runs in a shared mm.
 * CLONE_VFORK uses a separate stack; the parent is suspended until child exit.
 * stdin EOF releases the owned child; the parent always reaps it. */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <linux/kcmp.h>
#include <pthread.h>
#include <stdatomic.h>
#include <sched.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/stat.h>
#include <sys/wait.h>
#include <unistd.h>

_Static_assert(KCMP_VM == 1 && KCMP_FILES == 2 && KCMP_FS == 3,
    "native kcmp UAPI must match the narrow Rust syscall boundary");

static pid_t owner;
static const size_t stack_size = 65536;
static void *candidate_mapping;
static int thread_ready[2];
static int split_filesystem;
static int split_mount_namespace;
static int owned_negative_fd = -1;
enum { MANY_MEMBERS = 32 };
static int member_controls[MANY_MEMBERS][2];
static int member_indices[MANY_MEMBERS];
static const char *program_path;
static const char *candidate_path;
extern char **environ;

static void fail(const char *what) { perror(what); exit(1); }

static void map_candidate(const char *path) {
    int fd = open(path, O_RDONLY | O_CLOEXEC);
    if (fd < 0) fail("open candidate");
    void *mapping = mmap(NULL, 4096, PROT_READ, MAP_PRIVATE, fd, 0);
    if (mapping == MAP_FAILED) fail("mmap candidate");
    candidate_mapping = mapping;
    if (close(fd)) fail("close candidate");
}

/* Shared by process and thread-group owners; no allocator or global exit. */
static int mapping_commands(void) {
    for (;;) {
        char byte;
        long result;
        do { result = syscall(SYS_read, STDIN_FILENO, &byte, 1); }
        while (result < 0 && errno == EINTR);
        if (result == 0) return 0;
        if (result == 1 && byte == 'c' && owned_negative_fd >= 0) {
            if (syscall(SYS_close, owned_negative_fd) != 0) return 23;
            owned_negative_fd = -1;
            if (syscall(SYS_write, STDOUT_FILENO, "CLOSED\n", 7) != 7) return 24;
            continue;
        }
        if (result != 1 || byte != 'r') return 5;
        /* Replace only the fixture's owned candidate range, across its mm. */
        long replacement = syscall(SYS_mmap, candidate_mapping, 4096, PROT_READ,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
        if ((void *)replacement != candidate_mapping) return 9;
        if (syscall(SYS_write, STDOUT_FILENO, "REMAPPED\n", 9) != 9) return 10;
    }
}

static int child_ready(void *unused) {
    (void)unused;
    /* Direct syscalls avoid libc shared-mm state and exit_group. */
    if (syscall(SYS_prctl, PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0) != 0)
        syscall(SYS_exit, 2);
    if ((pid_t)syscall(SYS_getppid) != owner) syscall(SYS_exit, 3);
    alarm(35);
    char line[96];
    int length = snprintf(line, sizeof(line), "READY %ld %ld\n",
        (long)owner, (long)syscall(SYS_getpid));
    if (length <= 0 || (size_t)length >= sizeof(line) ||
        syscall(SYS_write, STDOUT_FILENO, line, (size_t)length) != length)
        syscall(SYS_exit, 4);
    syscall(SYS_exit, mapping_commands());
    return 5;
}

static int thread_wait(void *split) {
    char ready = 'R';
    if (split != NULL && syscall(SYS_unshare,
        split_mount_namespace ? CLONE_NEWNS : CLONE_FS) != 0) ready = 'E';
    if (syscall(SYS_write, thread_ready[1], &ready, 1) != 1)
        syscall(SYS_exit_group, 11);
    for (;;) syscall(SYS_ppoll, NULL, 0, NULL, NULL, 8);
    return 0;
}

static int many_member(void *argument) {
    int selected = *(int *)argument;
    if (syscall(SYS_prctl, PR_SET_PDEATHSIG, SIGKILL, 0, 0, 0) != 0)
        syscall(SYS_exit, 12);
    if ((pid_t)syscall(SYS_getppid) != owner) syscall(SYS_exit, 13);
    alarm(35);
    for (int index = 0; index < MANY_MEMBERS; ++index) {
        syscall(SYS_close, member_controls[index][1]);
        if (index != selected) syscall(SYS_close, member_controls[index][0]);
    }
    if (syscall(SYS_dup3, member_controls[selected][0], STDIN_FILENO, 0) != STDIN_FILENO)
        syscall(SYS_exit, 14);
    syscall(SYS_close, member_controls[selected][0]);
    syscall(SYS_close, thread_ready[0]);
    if (syscall(SYS_write, thread_ready[1], "R", 1) != 1) syscall(SYS_exit, 15);
    syscall(SYS_close, thread_ready[1]);
    char command;
    long result;
    do { result = syscall(SYS_read, STDIN_FILENO, &command, 1); }
    while (result < 0 && errno == EINTR);
    if (result == 0) syscall(SYS_exit, 0);
    if (result == 1 && command == 'e') {
        char *arguments[] = { (char *)program_path, "foreign-exec", (char *)candidate_path, NULL };
        syscall(SYS_execve, program_path, arguments, environ);
    }
    syscall(SYS_exit, 16);
    return 16;
}

static int many_members(void) {
    pid_t members[MANY_MEMBERS];
    void *stacks[MANY_MEMBERS];
    if (pipe2(thread_ready, O_CLOEXEC)) fail("member ready pipe");
    for (int index = 0; index < MANY_MEMBERS; ++index) {
        if (pipe2(member_controls[index], O_CLOEXEC)) fail("member control pipe");
        member_indices[index] = index;
    }
    for (int index = 0; index < MANY_MEMBERS; ++index) {
        stacks[index] = mmap(NULL, stack_size, PROT_READ | PROT_WRITE,
            MAP_PRIVATE | MAP_ANONYMOUS | MAP_STACK, -1, 0);
        if (stacks[index] == MAP_FAILED) fail("member stack");
        members[index] = clone(many_member, (char *)stacks[index] + stack_size,
            CLONE_VM | SIGCHLD, &member_indices[index]);
        if (members[index] < 0) fail("member clone");
    }
    if (close(thread_ready[1])) fail("close member readiness writer");
    for (int index = 0; index < MANY_MEMBERS; ++index) {
        char ready;
        ssize_t result;
        do { result = read(thread_ready[0], &ready, 1); } while (result < 0 && errno == EINTR);
        if (result != 1 || ready != 'R') fail("member readiness");
        if (close(member_controls[index][0])) fail("close member control reader");
    }
    if (close(thread_ready[0])) fail("close member readiness reader");
    printf("READY %ld %ld\nMEMBERS", (long)owner, (long)members[0]);
    for (int index = 0; index < MANY_MEMBERS; ++index) printf(" %ld", (long)members[index]);
    if (printf("\n") < 0 || fflush(stdout)) fail("members ready");
    int success = 1;
    for (;;) {
        char command;
        ssize_t result;
        do { result = read(STDIN_FILENO, &command, 1); } while (result < 0 && errno == EINTR);
        if (result == 0) break;
        if (result != 1 || command != 'e' ||
            write(member_controls[MANY_MEMBERS - 1][1], "e", 1) != 1) {
            success = 0;
            break;
        }
    }
    for (int index = 0; index < MANY_MEMBERS; ++index) {
        if (close(member_controls[index][1])) success = 0;
    }
    for (int index = 0; index < MANY_MEMBERS; ++index) {
        int status;
        pid_t waited;
        do { waited = waitpid(members[index], &status, 0); } while (waited < 0 && errno == EINTR);
        if (waited != members[index] || !WIFEXITED(status) || WEXITSTATUS(status) != 0) success = 0;
        if (munmap(stacks[index], stack_size)) success = 0;
    }
    return success ? 0 : 17;
}

static _Atomic pid_t survivor_tids[2];
static int survivor_indices[2] = { 0, 1 };
static _Atomic pid_t warm_tid;

static void *warm_pthread_exit(void *unused) {
    (void)unused;
    atomic_store(&warm_tid, (pid_t)syscall(SYS_gettid));
    pthread_exit(NULL);
}

static void *survivor_worker(void *argument) {
    int index = *(int *)argument;
    atomic_store(&survivor_tids[index], (pid_t)syscall(SYS_gettid));
    if (write(thread_ready[1], "R", 1) != 1) _exit(19);
    for (;;) pause();
    return NULL;
}

static int member_exit_fixture(void) {
    char negative_path[4096];
    int path_length = snprintf(negative_path, sizeof(negative_path), "%s.negative", candidate_path);
    if (path_length <= 0 || (size_t)path_length >= sizeof(negative_path)) return 25;
    owned_negative_fd = open(negative_path, O_RDONLY | O_CLOEXEC);
    if (owned_negative_fd < 0) fail("open owned negative descriptor");
    /* Warm real pthread unwinding before publication, so libc's initial
     * libgcc load cannot itself mutate the published map snapshot. */
    pthread_t warm;
    int error = pthread_create(&warm, NULL, warm_pthread_exit, NULL);
    if (error) { errno = error; fail("warm pthread create"); }
    error = pthread_join(warm, NULL);
    if (error) { errno = error; fail("warm pthread join"); }
    /* pthread_join wakes at clear_child_tid; wait for actual removal from our
     * owned task directory before admitting the fixed three-task fixture. */
    char warm_path[96];
    int length = snprintf(warm_path, sizeof(warm_path), "/proc/self/task/%ld",
        (long)atomic_load(&warm_tid));
    if (length <= 0 || (size_t)length >= sizeof(warm_path)) return 22;
    while (access(warm_path, F_OK) == 0) sched_yield();
    if (errno != ENOENT) fail("warm pthread departure");
    if (pipe2(thread_ready, O_CLOEXEC)) fail("survivor readiness pipe");
    pthread_t survivors[2];
    for (int index = 0; index < 2; ++index) {
        error = pthread_create(&survivors[index], NULL, survivor_worker, &survivor_indices[index]);
        if (error) { errno = error; fail("survivor pthread create"); }
    }
    for (int index = 0; index < 2; ++index) {
        char ready;
        ssize_t result;
        do { result = read(thread_ready[0], &ready, 1); } while (result < 0 && errno == EINTR);
        if (result != 1 || ready != 'R') fail("survivor ready");
    }
    printf("READY %ld %ld\nSURVIVORS %ld %ld\nSLOT %d\n", (long)owner,
        (long)atomic_load(&survivor_tids[0]), (long)atomic_load(&survivor_tids[0]),
        (long)atomic_load(&survivor_tids[1]), owned_negative_fd);
    if (fflush(stdout)) fail("survivors ready");
    char command;
    ssize_t result;
    do { result = read(STDIN_FILENO, &command, 1); } while (result < 0 && errno == EINTR);
    if (result == 0) return 0;
    if (result == 1 && command == 'n') {
        /* A non-leader pidfd becomes readable on this actual task's exit.
         * Keep the leader as command owner and the other sibling alive. */
        error = pthread_cancel(survivors[1]);
        if (error) { errno = error; fail("cancel owned representative"); }
        error = pthread_join(survivors[1], NULL);
        if (error) { errno = error; fail("join owned representative"); }
        if (printf("MEMBER-EXIT\n") < 0 || fflush(stdout)) fail("member exit acknowledgement");
        return mapping_commands();
    }
    return 21;
}

/* Reparent only an owned mapped representative. The supervisor is its own
 * subreaper; closing the two control pipes releases and reaps both children. */
static int reparent_fixture(void) {
    int parent_control[2], representative_control[2], ready[2];
    if (prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) != 0) fail("owned subreaper");
    if (pipe2(parent_control, O_CLOEXEC) || pipe2(representative_control, O_CLOEXEC)
        || pipe2(ready, O_CLOEXEC)) fail("reparent pipes");
    pid_t parent = fork();
    if (parent < 0) fail("intermediate parent");
    if (parent == 0) {
        alarm(35);
        close(parent_control[1]); close(representative_control[1]); close(ready[0]);
        pid_t representative = fork();
        if (representative < 0) _exit(25);
        if (representative == 0) {
            alarm(35);
            close(parent_control[0]);
            pid_t pid = getpid();
            if (write(ready[1], &pid, sizeof(pid)) != (ssize_t)sizeof(pid)) _exit(26);
            close(ready[1]);
            char command;
            ssize_t result;
            do { result = read(representative_control[0], &command, 1); }
            while (result < 0 && errno == EINTR);
            _exit(result == 0 ? 0 : 27);
        }
        close(representative_control[0]); close(ready[1]);
        char command;
        ssize_t result;
        do { result = read(parent_control[0], &command, 1); }
        while (result < 0 && errno == EINTR);
        _exit(result == 0 ? 0 : 28);
    }
    close(parent_control[0]); close(representative_control[0]); close(ready[1]);
    pid_t representative;
    ssize_t result;
    do { result = read(ready[0], &representative, sizeof(representative)); }
    while (result < 0 && errno == EINTR);
    if (result != (ssize_t)sizeof(representative)) fail("reparent readiness");
    char closed;
    do { result = read(ready[0], &closed, 1); } while (result < 0 && errno == EINTR);
    if (result != 0) fail("owned readiness descriptor closure");
    close(ready[0]);
    printf("READY %ld %ld\n", (long)parent, (long)representative);
    if (fflush(stdout)) fail("reparent ready");
    char command;
    do { result = read(STDIN_FILENO, &command, 1); } while (result < 0 && errno == EINTR);
    if (result != 0 && (result != 1 || command != 'p')) return 29;
    int requested = result == 1;
    close(parent_control[1]);
    int status;
    pid_t waited;
    do { waited = waitpid(parent, &status, 0); } while (waited < 0 && errno == EINTR);
    if (waited != parent || !WIFEXITED(status) || WEXITSTATUS(status))
        fail("reap intermediate parent");
    if (requested) {
        if (printf("REPARENTED\n") < 0 || fflush(stdout)) fail("reparent acknowledgement");
        do { result = read(STDIN_FILENO, &command, 1); } while (result < 0 && errno == EINTR);
        if (result != 0 && (result != 1 || command != 'q')) return 30;
    }
    close(representative_control[1]);
    do { waited = waitpid(representative, &status, 0); } while (waited < 0 && errno == EINTR);
    if (waited != representative || !WIFEXITED(status) || WEXITSTATUS(status))
        fail("reap owned representative");
    return 0;
}

/* Command-driven births after capture. Context sharing and reference capture
 * remain separately observable; only these owned fixture tasks are changed. */
static pthread_mutex_t late_lock = PTHREAD_MUTEX_INITIALIZER;
static pthread_cond_t late_condition = PTHREAD_COND_INITIALIZER;
static int late_stop, late_holder, late_open;
static int late_depart[32], late_joined[32];
static _Atomic pid_t late_tid[32];
struct late_argument { size_t index; int mode; };
static struct late_argument late_arguments[32];
enum { LATE_FILES = 1, LATE_FS = 2, LATE_AFTER = 4, LATE_HOLDER = 8 };
static void *late_thread(void *argument) {
    const struct late_argument *input = argument;
    size_t index = input->index;
    int mode = input->mode;
    atomic_store(&late_tid[index], (pid_t)syscall(SYS_gettid));
    int fd = -1;
    int flags = ((mode & LATE_FILES) ? CLONE_FILES : 0)
        | ((mode & LATE_FS) ? CLONE_FS : 0);
    if (flags && unshare(flags)) fail("late private task contexts");
    if (mode & LATE_HOLDER) {
        fd = open(candidate_path, O_RDONLY | O_CLOEXEC | O_DIRECTORY);
        if (fd < 0) fail("late candidate directory");
        if ((mode & LATE_FS) && fchdir(fd)) fail("late private candidate cwd");
        if ((mode & LATE_FS) && !(mode & LATE_FILES)) {
            if (close(fd)) fail("late private cwd descriptor close");
            fd = -1;
        }
    }
    if (pthread_mutex_lock(&late_lock)) fail("late task lock");
    if (write(thread_ready[1], "r", 1) != 1) fail("late task ready");
    while (!late_stop && !late_depart[index]) {
        if ((mode & LATE_AFTER) && late_open && fd < 0) {
            fd = open(candidate_path, O_RDONLY | O_CLOEXEC | O_DIRECTORY);
            if (fd < 0) fail("post-classification candidate directory");
            if (write(thread_ready[1], "h", 1) != 1) fail("late holder ready");
        }
        if (pthread_cond_wait(&late_condition, &late_lock)) fail("late task wait");
    }
    if (pthread_mutex_unlock(&late_lock)) fail("late task unlock");
    if (fd >= 0 && close(fd)) fail("late candidate close");
    return NULL;
}

static int late_threads_fixture(int holder) {
    late_holder = holder;
    if (pipe2(thread_ready, O_CLOEXEC)) fail("late readiness pipe");
    pthread_t threads[32];
    size_t count = 0;
    pid_t foreign = -1;
    if (write(STDOUT_FILENO, "EXECUTED\n", 9) != 9) fail("late fixture ready");
    for (;;) {
        char command, ready;
        ssize_t result;
        do { result = read(STDIN_FILENO, &command, 1); } while (result < 0 && errno == EINTR);
        if (result == 0) break;
        if (result != 1) fail("late fixture command");
        if (command == 'r' || command == 'o') {
            // Only the separately owned user+PID namespace may select a TID.
            // Refuse the host/ancestor PID namespace even when invoked as root.
            char namespace_text[4096];
            FILE *status = fopen("/proc/self/status", "re");
            int inner_init = 0;
            if (!status) fail("owned PID namespace status");
            while (fgets(namespace_text, sizeof(namespace_text), status))
                if (!strncmp(namespace_text, "PPid:", 5) && atoi(namespace_text + 5) == 1) inner_init = 1;
            if (fclose(status) || !inner_init || count != 1 || !late_joined[0])
                fail("chosen TID requires owned namespace and departed first task");
            struct stat own_user, init_user;
            if (stat("/proc/self/ns/user", &own_user) || stat("/proc/1/ns/user", &init_user)
                || own_user.st_ino != init_user.st_ino) fail("owned user namespace identity");
            unsigned inner, outer, length;
            FILE *mapping = fopen("/proc/self/uid_map", "re");
            if (!mapping || fscanf(mapping, "%u %u %u", &inner, &outer, &length) != 3
                || inner != 0 || length != 1 || fclose(mapping))
                fail("chosen TID requires a single-UID owned user namespace");
            // The harness binds this fixture to its private namespace before
            // sending r. ns_last_pid is namespaced and never changed by default.
            FILE *last = fopen("/proc/sys/kernel/ns_last_pid", "we");
            pid_t wanted = atomic_load(&late_tid[0]);
            if (!last || fprintf(last, "%d\n", wanted - 1) < 0 || fclose(last))
                fail("owned namespace last PID");
            if (command == 'o') {
                foreign = fork();
                if (foreign < 0) fail("owned foreign replacement fork");
                if (foreign == 0) {
                    int fd = open(candidate_path, O_RDONLY | O_CLOEXEC | O_DIRECTORY);
                    if (fd < 0 || fchdir(fd)) fail("owned foreign candidate holder");
                    if (write(thread_ready[1], "p", 1) != 1) fail("foreign holder ready");
                    for (;;) pause();
                }
                if (foreign != wanted) fail("chosen foreign TID was not reused");
                do { result = read(thread_ready[0], &ready, 1); } while (result < 0 && errno == EINTR);
                if (result != 1 || ready != 'p') fail("foreign holder witness");
                if (write(STDOUT_FILENO, "PROCESS\n", 8) != 8) fail("foreign holder report");
                continue;
            }
            command = 'g';
        }
        if (command == 'd') {
            size_t index = 0;
            while (index < count && late_joined[index]) ++index;
            if (index == count) fail("no owned late task to depart");
            if (pthread_mutex_lock(&late_lock)) fail("late departure lock");
            late_depart[index] = 1;
            if (pthread_cond_broadcast(&late_condition)) fail("late departure signal");
            if (pthread_mutex_unlock(&late_lock)) fail("late departure unlock");
            if (pthread_join(threads[index], NULL)) fail("late departure join");
            late_joined[index] = 1;
            if (write(STDOUT_FILENO, "DEPARTED\n", 9) != 9) fail("late departure report");
            continue;
        }
        if (command == 'h') {
            if (!(late_holder & LATE_AFTER) || count != 1) fail("late holder command");
            if (pthread_mutex_lock(&late_lock)) fail("late holder lock");
            late_open = 1;
            if (pthread_cond_broadcast(&late_condition)) fail("late holder signal");
            if (pthread_mutex_unlock(&late_lock)) fail("late holder unlock");
            do { result = read(thread_ready[0], &ready, 1); } while (result < 0 && errno == EINTR);
            if (result != 1 || ready != 'h') fail("late holder witness");
            if (write(STDOUT_FILENO, "HELD\n", 5) != 5) fail("late holder report");
            continue;
        }
        if ((command != 'b' && command != 'f' && command != 'g') || count == 32)
            fail("late fixture birth command");
        int mode = command == 'f' ? LATE_FILES
            : command == 'g' ? (LATE_FILES | LATE_FS | LATE_HOLDER) : late_holder;
        late_arguments[count] = (struct late_argument){count, mode};
        if (pthread_create(&threads[count], NULL, late_thread, &late_arguments[count])) fail("late task birth");
        ++count;
        do { result = read(thread_ready[0], &ready, 1); } while (result < 0 && errno == EINTR);
        if (result != 1 || ready != 'r') fail("late readiness witness");
        if (command == 'g' && atomic_load(&late_tid[count - 1]) != atomic_load(&late_tid[0]))
            fail("chosen TID was not reused");
        if (write(STDOUT_FILENO, "THREAD\n", 7) != 7) fail("late task report");
    }
    if (foreign > 0) {
        int status;
        if (kill(foreign, SIGTERM)) fail("owned foreign release");
        while (waitpid(foreign, &status, 0) < 0) if (errno != EINTR) fail("owned foreign reap");
    }
    if (pthread_mutex_lock(&late_lock)) fail("late shutdown lock");
    late_stop = 1;
    if (pthread_cond_broadcast(&late_condition)) fail("late task release");
    if (pthread_mutex_unlock(&late_lock)) fail("late shutdown unlock");
    for (size_t index = 0; index < count; ++index)
        if (!late_joined[index] && pthread_join(threads[index], NULL)) fail("late task join");
    return 0;
}

/* Owned O_TMPFILE fixture: keep the same FD and mmap across a real linkat.
 * Each command ACK follows the completed syscall; EOF closes all references. */
static int unlinked_regular_fixture(const char *directory) {
    char outside[4096], linked[4096];
    int length = snprintf(outside, sizeof outside, "%s/outside", directory);
    if (length < 0 || (size_t)length >= sizeof outside) return 64;
    length = snprintf(linked, sizeof linked, "%s/candidate/relinked", directory);
    if (length < 0 || (size_t)length >= sizeof linked) return 64;
    int descriptor = open(outside, O_TMPFILE | O_RDWR | O_CLOEXEC, 0600);
    if (descriptor < 0) fail("owned O_TMPFILE");
    if (ftruncate(descriptor, 4096)) fail("owned O_TMPFILE length");
    void *mapping = mmap(NULL, 4096, PROT_READ, MAP_SHARED, descriptor, 0);
    if (mapping == MAP_FAILED) fail("owned O_TMPFILE mmap");
    printf("READY %ld %d\n", (long)getpid(), descriptor);
    if (fflush(stdout)) fail("owned O_TMPFILE readiness");
    for (;;) {
        char command;
        ssize_t count;
        do { count = read(STDIN_FILENO, &command, 1); } while (count < 0 && errno == EINTR);
        if (!count) break;
        if (count != 1 || command != 'l') return 65;
        if (linkat(descriptor, "", AT_FDCWD, linked, AT_EMPTY_PATH)) fail("owned O_TMPFILE linkat");
        if (write(STDOUT_FILENO, "LINKED\n", 7) != 7) fail("owned O_TMPFILE acknowledgement");
    }
    if (munmap(mapping, 4096) || close(descriptor)) fail("owned O_TMPFILE release");
    return 0;
}

int main(int argc, char **argv) {
    if (argc != 3) return 64;
    alarm(40);
    program_path = argv[0];
    candidate_path = argv[2];
    if (!strcmp(argv[1], "unlinked-regular")) return unlinked_regular_fixture(argv[2]);
    if (!strcmp(argv[1], "late-threads")) return late_threads_fixture(0);
    if (!strcmp(argv[1], "late-holder-threads")) return late_threads_fixture(LATE_FILES | LATE_FS | LATE_HOLDER);
    if (!strcmp(argv[1], "late-files-threads")) return late_threads_fixture(LATE_FILES);
    if (!strcmp(argv[1], "late-fs-threads")) return late_threads_fixture(LATE_FS);
    if (!strcmp(argv[1], "late-files-holder-threads")) return late_threads_fixture(LATE_FILES | LATE_HOLDER);
    if (!strcmp(argv[1], "late-fs-holder-threads")) return late_threads_fixture(LATE_FS | LATE_HOLDER);
    if (!strcmp(argv[1], "late-post-holder-threads")) return late_threads_fixture(LATE_AFTER);
    if (!strcmp(argv[1], "foreign-exec")) {
        map_candidate(argv[2]);
        if (write(STDOUT_FILENO, "EXECUTED\n", 9) != 9) return 18;
        return mapping_commands();
    }
    if (!strcmp(argv[1], "exec-child")) {
        owner = getppid();
        map_candidate(argv[2]);
        return child_ready(NULL);
    }
    owner = getpid();
    map_candidate(argv[2]);
    if (!strcmp(argv[1], "many-clone")) return many_members();
    if (!strcmp(argv[1], "member-exit")) return member_exit_fixture();
    if (!strcmp(argv[1], "reparent")) return reparent_fixture();
    split_mount_namespace = !strcmp(argv[1], "split-mount-fd-threads")
        || !strcmp(argv[1], "split-mount-single-fd-threads");
    int descriptor_threads = !strcmp(argv[1], "fd-threads") || split_mount_namespace;
    split_filesystem = !strcmp(argv[1], "split-fs-threads") || split_mount_namespace;
    if (descriptor_threads) {
        /* Real retained regular FDs in one shared files_struct. */
        int descriptors = !strcmp(argv[1], "split-mount-single-fd-threads") ? 1 : 64;
        for (int index = 0; index < descriptors; ++index) {
            int descriptor = open(argv[2], O_RDONLY | O_CLOEXEC);
            if (descriptor < 0) fail("open shared descriptor");
            if (index == 0) owned_negative_fd = descriptor;
        }
    }
    if (!strcmp(argv[1], "threads") || !strcmp(argv[1], "large-threads")
        || split_filesystem || descriptor_threads) {
        if (pipe2(thread_ready, O_CLOEXEC)) fail("thread ready pipe");
        pid_t last = 0;
        int count = !strcmp(argv[1], "large-threads") || !strcmp(argv[1], "fd-threads") ? 128 : 8;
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
        return mapping_commands();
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
