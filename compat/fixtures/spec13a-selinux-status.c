// Disposable guest only. Export the live selinuxfs enforcement flag without
// sharing the control filesystem or changing container-domain permissions.
#define _GNU_SOURCE
#define FUSE_USE_VERSION 31
#include <errno.h>
#include <fcntl.h>
#include <fuse3/fuse.h>
#include <grp.h>
#include <linux/magic.h>
#include <stdio.h>
#include <string.h>
#include <sys/prctl.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <unistd.h>

#define VIEW "/run/enforce-view"

static int flag;

static void *start(struct fuse_conn_info *conn, struct fuse_config *cfg) {
    (void)conn;
    cfg->direct_io = 1;
    cfg->attr_timeout = cfg->entry_timeout = cfg->negative_timeout = 0;
    // Only the mount setup needs root. Open the fixed inode after dropping
    // privileges. Never resolve a caller-provided path in the guest.
    if (setgroups(0, NULL) || setgid(65534) || setuid(65534) ||
        prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) || prctl(PR_SET_DUMPABLE, 0)) {
        perror("drop privileges");
        _exit(1);
    }
    flag = open("/sys/fs/selinux/enforce", O_RDONLY | O_CLOEXEC | O_NOFOLLOW);
    struct statfs fs;
    struct stat st;
    if (flag < 0 || fstatfs(flag, &fs) || fs.f_type != SELINUX_MAGIC ||
        fstat(flag, &st) || !S_ISREG(st.st_mode)) {
        fprintf(stderr, "missing selinuxfs enforcement flag\n");
        _exit(1);
    }
    fprintf(stderr, "uid=%u dev=%lu inode=%lu\n", getuid(),
            (unsigned long)st.st_dev, (unsigned long)st.st_ino);
    return NULL;
}

static int attributes(const char *path, struct stat *st, struct fuse_file_info *fi) {
    (void)fi;
    memset(st, 0, sizeof(*st));
    if (!strcmp(path, "/")) {
        st->st_mode = S_IFDIR | 0555;
        st->st_nlink = 2;
        return 0;
    }
    if (strcmp(path, "/enforce")) return -ENOENT;
    if (fstat(flag, st)) return -errno;
    // selinuxfs reports zero length. Size-aware readers need the actual
    // payload length. Discard the sample and fetch again on every read.
    char scratch[16];
    ssize_t n = pread(flag, scratch, sizeof(scratch), 0);
    if (n < 0) return -errno;
    st->st_size = n;
    st->st_mode = S_IFREG | 0444;
    return 0;
}

static int list(const char *path, void *buf, fuse_fill_dir_t fill, off_t off,
                struct fuse_file_info *fi, enum fuse_readdir_flags flags) {
    (void)off;
    (void)fi;
    (void)flags;
    if (strcmp(path, "/")) return -ENOENT;
    fill(buf, ".", NULL, 0, 0);
    fill(buf, "..", NULL, 0, 0);
    fill(buf, "enforce", NULL, 0, 0);
    return 0;
}

static int open_flag(const char *path, struct fuse_file_info *fi) {
    if (strcmp(path, "/enforce")) return -ENOENT;
    if ((fi->flags & O_ACCMODE) != O_RDONLY) return -EROFS;
    fi->direct_io = 1;
    return 0;
}

static int read_flag(const char *path, char *buf, size_t len, off_t off, struct fuse_file_info *fi) {
    (void)fi;
    if (strcmp(path, "/enforce")) return -ENOENT;
    ssize_t n = pread(flag, buf, len, off);
    if (n < 0) return -errno;
    fprintf(stderr, "pid=%d offset=%ld bytes=%zd first=%02x\n", fuse_get_context()->pid,
            (long)off, n, n ? (unsigned char)buf[0] : 0);
    return (int)n;
}

int main(void) {
    static const struct fuse_operations ops = {
        .init = start, .getattr = attributes, .readdir = list, .open = open_flag, .read = read_flag,
    };
    // Never cover an existing path. The guest tears down the directory
    // after unmounting and stopping this unprivileged process.
    if (mkdir(VIEW, 0700)) {
        perror(VIEW);
        return 1;
    }
    char *args[] = {"enforcing", "-f", "-s", "-o",
        "ro,nodev,nosuid,noexec,default_permissions,context=system_u:object_r:container_file_t:s0",
        VIEW, NULL};
    return fuse_main((int)(sizeof(args) / sizeof(args[0])) - 1, args, &ops, NULL);
}
