#define _GNU_SOURCE

#include <errno.h>
#include <limits.h>
#include <signal.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/syscall.h>
#include <unistd.h>

static int is_pending(int fd, const char *folder) {
    char link_path[64];
    char path[PATH_MAX];
    int written = snprintf(link_path, sizeof link_path, "/proc/self/fd/%d", fd);
    if (written < 0 || (size_t)written >= sizeof link_path) {
        return 0;
    }
    ssize_t length = readlink(link_path, path, sizeof path - 1);
    if (length < 0) {
        return 0;
    }
    path[length] = '\0';
    size_t parent_length = strlen(folder);
    const char prefix[] = "/.milestones-";
    const char suffix[] = ".pending";
    return (size_t)length == parent_length + (sizeof prefix - 1) + 36 + (sizeof suffix - 1)
        && strncmp(path, folder, parent_length) == 0
        && strncmp(path + parent_length, prefix, sizeof prefix - 1) == 0
        && strcmp(path + length - (sizeof suffix - 1), suffix) == 0;
}

ssize_t write(int fd, const void *bytes, size_t count) {
    const char *folder = getenv("MILESTONES_TEST_FAULT_FOLDER");
    const char *fault = getenv("MILESTONES_TEST_WRITE_FAULT");
    if (count > 0 && folder != NULL && fault != NULL && is_pending(fd, folder)) {
        if (strcmp(fault, "full") == 0) {
            errno = ENOSPC;
            return -1;
        }
        if (strcmp(fault, "stop") == 0) {
            ssize_t written = syscall(SYS_write, fd, bytes, 1);
            if (written == 1) {
                raise(SIGSTOP);
            }
            return written;
        }
    }
    return syscall(SYS_write, fd, bytes, count);
}
