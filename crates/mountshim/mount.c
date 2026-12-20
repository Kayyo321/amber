/*
 * Amber's mount shim: the two calls that Rattle's std::os::linux lacks. Nothing else is linked from C.
 *
 * Contract of both functions, which the daemon's `extern "C"` block repeats:
 *   - `target`, and `source` where there is one, point to their `_len` readable bytes, the last of which is
 *     the only NUL.
 *   - The function reads only those bytes, writes no memory that the caller can see, keeps no pointer,
 *     and returns 0 on success or minus Linux's error number. It never returns a positive number.
 *   - It makes exactly one system call, mount(2) or umount2(2), apart from what snprintf needs.
 */
#define _GNU_SOURCE
#include <errno.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>
#include <sys/mount.h>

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
