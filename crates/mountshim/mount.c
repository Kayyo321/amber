/*
 * Amber's mount shim: the calls that Rattle's std::os::linux lacks. mount(2) and umount2(2) need
 * CAP_SYS_ADMIN. Without it, the daemon runs the setuid helper fusermount3, which mounts for it and
 * hands back the /dev/fuse descriptor over a socket pair. Starting a process and receiving a descriptor
 * are the two things Rattle's std can't do yet, so they live here too.
 *
 * Contract of the four functions, which the daemon's `extern "C"` block repeats:
 *   - `target`, and `source` where there is one, point to their `_len` readable bytes, the last of which is
 *     the only NUL.
 *   - The function reads only those bytes, writes no memory that the caller can see, keeps no pointer,
 *     and returns a negative errno on failure. On success only helper mount returns an fd, the rest return zero.
 *   - amber_mount and amber_umount make exactly one system call, mount(2) or umount2(2), apart from what
 *     snprintf needs. amber_helper_mount and amber_helper_umount start the helper and wait for it, and
 *     amber_helper_mount returns a descriptor that the caller then owns.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/mount.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <unistd.h>

static int is_string(const char *text, size_t len) {
    return len > 0 && text[len - 1] == '\0' && memchr(text, '\0', len) == text + len - 1;
}

/*
 * Mounts the FUSE session on `fd` at `target`, for the user `uid` and group `gid`, with no setuid,
 * device or execution privileges, and with the kernel's permission checks. `source` is what the mount
 * table lists as the mount's source: Amber passes its state directory.
 */
int amber_mount(const char *source, size_t source_len, const char *target, size_t target_len, unsigned fd,
                unsigned uid, unsigned gid) {
    if (!is_string(source, source_len) || !is_string(target, target_len)) {
        return -EINVAL;
    }
    char options[128];
    int written = snprintf(options, sizeof options, "fd=%u,rootmode=40000,user_id=%u,group_id=%u,default_permissions",
                           fd, uid, gid);
    if (written < 0 || (size_t)written >= sizeof options) {
        return -EINVAL;
    }
    if (mount(source, target, "fuse.amber", MS_NOSUID | MS_NODEV | MS_NOEXEC, options) != 0) {
        int error = errno;
        return error > 0 ? -error : -EIO;
    }
    return 0;
}

/* Detaches the mount at `target`. It fails with -EBUSY while a file there is open. */
int amber_umount(const char *target, size_t target_len) {
    if (!is_string(target, target_len)) {
        return -EINVAL;
    }
    if (umount2(target, 0) != 0) {
        int error = errno;
        return error > 0 ? -error : -EIO;
    }
    return 0;
}

/*
 * The helper, at a pinned path. PATH is never searched, so a directory on it can't stand in for the
 * helper. The first of these that exists is used.
 */
static const char *const HELPERS[] = {"/usr/bin/fusermount3", "/bin/fusermount3", "/usr/local/bin/fusermount3"};

static const char *helper_path(void) {
    for (size_t i = 0; i < sizeof HELPERS / sizeof HELPERS[0]; i++) {
        if (access(HELPERS[i], X_OK) == 0) {
            return HELPERS[i];
        }
    }
    return NULL;
}

/*
 * Runs the helper with `argv` and the environment `envp`, and waits for it. Returns its exit status,
 * or minus an error number if it couldn't be started. `keep` is a descriptor that the helper inherits,
 * or -1.
 */
static int run_helper(const char *path, char *const argv[], char *const envp[], int keep) {
    pid_t child = fork();
    if (child < 0) {
        return -errno;
    }
    if (child == 0) {
        if (keep >= 0) {
            int flags = fcntl(keep, F_GETFD);
            if (flags < 0 || fcntl(keep, F_SETFD, flags & ~FD_CLOEXEC) < 0) {
                _exit(126);
            }
        }
        execve(path, argv, envp);
        _exit(127);
    }
    int status = 0;
    while (waitpid(child, &status, 0) < 0) {
        if (errno != EINTR) {
            return -errno;
        }
    }
    return WIFEXITED(status) ? WEXITSTATUS(status) : 128;
}

/* Receives one descriptor sent with SCM_RIGHTS, or returns -1. */
static int receive_fd(int socket_fd) {
    char byte = 0;
    struct iovec iov = {.iov_base = &byte, .iov_len = 1};
    union {
        struct cmsghdr header;
        char space[CMSG_SPACE(sizeof(int))];
    } control;
    memset(&control, 0, sizeof control);
    struct msghdr message = {
        .msg_iov = &iov,
        .msg_iovlen = 1,
        .msg_control = control.space,
        .msg_controllen = sizeof control.space,
    };
    ssize_t got;
    do {
        got = recvmsg(socket_fd, &message, MSG_CMSG_CLOEXEC);
    } while (got < 0 && errno == EINTR);
    if (got <= 0 || (message.msg_flags & MSG_CTRUNC) != 0) {
        return -1;
    }
    struct cmsghdr *header = CMSG_FIRSTHDR(&message);
    if (header == NULL || header->cmsg_level != SOL_SOCKET || header->cmsg_type != SCM_RIGHTS ||
        header->cmsg_len != CMSG_LEN(sizeof(int))) {
        return -1;
    }
    int fd;
    memcpy(&fd, CMSG_DATA(header), sizeof fd);
    return fd;
}

/*
 * Mounts at `target` through fusermount3, listing `source` as the mount's source, with the same
 * options as amber_mount. Returns the new /dev/fuse descriptor, or minus an error number: -ENOENT
 * when no helper is installed, -EINVAL for a source that the helper's option syntax can't carry,
 * and -EPERM when the helper refused, after it printed why.
 */
int amber_helper_mount(const char *source, size_t source_len, const char *target, size_t target_len) {
    if (!is_string(source, source_len) || !is_string(target, target_len)) {
        return -EINVAL;
    }
    /* The helper splits its options at commas and reads backslashes as escapes. */
    if (strpbrk(source, ",\\") != NULL) {
        return -EINVAL;
    }
    const char *path = helper_path();
    if (path == NULL) {
        return -ENOENT;
    }
    char options[4352];
    int written = snprintf(options, sizeof options, "nosuid,nodev,noexec,default_permissions,subtype=amber,fsname=%s", source);
    if (written < 0 || (size_t)written >= sizeof options) {
        return -EINVAL;
    }
    int pair[2];
    if (socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, pair) != 0) {
        return -errno;
    }
    char commfd[32];
    snprintf(commfd, sizeof commfd, "_FUSE_COMMFD=%d", pair[1]);
    char *envp[] = {commfd, "PATH=/usr/bin:/bin", NULL};
    char *argv[] = {"fusermount3", "-o", options, "--", (char *)target, NULL};
    int status = run_helper(path, argv, envp, pair[1]);
    close(pair[1]);
    int fd = status == 0 ? receive_fd(pair[0]) : -1;
    close(pair[0]);
    if (status < 0) {
        return status;
    }
    if (fd < 0) {
        return -EPERM;
    }
    return fd;
}

/*
 * Detaches the mount at `target` through fusermount3. Returns 0, -ENOENT when no helper is installed,
 * or -EBUSY when the helper failed, which it does while a file there is open, after it printed why.
 */
int amber_helper_umount(const char *target, size_t target_len) {
    if (!is_string(target, target_len)) {
        return -EINVAL;
    }
    const char *path = helper_path();
    if (path == NULL) {
        return -ENOENT;
    }
    char *envp[] = {"PATH=/usr/bin:/bin", NULL};
    char *argv[] = {"fusermount3", "-u", "--", (char *)target, NULL};
    int status = run_helper(path, argv, envp, -1);
    if (status < 0) {
        return status;
    }
    return status == 0 ? 0 : -EBUSY;
}
