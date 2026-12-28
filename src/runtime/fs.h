/* ============================================================================
 * std/fs: files and folders
 *
 * Needs KRAKEN_RUNTIME_H, text.h and sys.h before it.
 *
 * Every function returns 0 or an error from sys.h. After an error, `out` is empty.
 * Links are followed, unless a comment says otherwise.
 * ============================================================================ */
#ifndef KR_STD_FS
#define KR_STD_FS

#include <dirent.h>
#include <sys/uio.h>

/* If it makes a new file, that gets the permissions `mode`, without those that the system
 * takes away for this user (see umask). */
KR_UNUSED static int kr_fs_open_as(KrStrView path, int flags, mode_t mode, int* fd) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    do *fd = open((const char*)name.ptr, flags | O_CLOEXEC, mode);
    while (*fd < 0 && errno == EINTR);
    if (*fd < 0) err = errno;
    kr_str_drop(&name);
    return err;
}

KR_UNUSED static int kr_fs_open(KrStrView path, int flags, int* fd) {
    return kr_fs_open_as(path, flags, 0666, fd);
}

/* ---- Whole files ---- */

/* What does not say its size, such as a pipe or a device, may never end. */
#define KR_FS_UNKNOWN_MOST ((size_t)64 << 20)

/* Reads a file as bytes. A file of more than `max` bytes is an error, so a server
 * can protect its memory. SIZE_MAX means no limit of your own. Then the most is half of the
 * memory that the computer or the container has, because the program needs some for itself.
 * For what does not say its size, it is 64 MB. */
KR_UNUSED static int kr_fs_read(KrStrView path, size_t max, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    int fd;
    int err = kr_fs_open(path, O_RDONLY, &fd);
    if (err != 0) return err;
    struct stat st;
    size_t size = 0;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0) size = (size_t)st.st_size;
    if (max == SIZE_MAX) {
        /* The file can grow while this reads it. */
        max = size > KR_FS_UNKNOWN_MOST && size > kr_sys_memory() / 2u ? 0 : size + KR_FS_UNKNOWN_MOST;
    }
    err = size > max ? KR_ERR_TOO_LARGE : kr_sys_read_all(fd, size, max, out);
    close(fd);
    return err;
}

/* Reads a file that must be valid UTF-8, for a Kraken `str`. */
KR_UNUSED static int kr_fs_read_text(KrStrView path, size_t max, KrStr* out) {
    int err = kr_fs_read(path, max, out);
    if (err == 0 && !kr_utf8_valid(kr_str_as_view(out))) {
        kr_str_drop(out);
        err = KR_ERR_NOT_TEXT;
    }
    return err;
}

/* ---- A file that stays open ---- */

/* Opens a file for `kr_fs_read_next`. Close it with `kr_sys_close`. */
KR_UNUSED static int kr_fs_open_read(KrStrView path, int* fd) {
    *fd = -1;
    int err = kr_fs_open(path, O_RDONLY, fd);
    if (err != 0) return err;
    struct stat st;
    if (fstat(*fd, &st) != 0) err = errno;
    else if (S_ISDIR(st.st_mode)) err = EISDIR;
    if (err != 0) kr_sys_close(fd);
    return err;
}

/* Opens a file for `kr_fs_write_more`, which needs `can_signal`. */
KR_UNUSED static int kr_fs_open_out(KrStrView path, int flags, int* fd, bool* can_signal) {
    int err = kr_fs_open(path, flags, fd);
    if (err != 0) return err;
    *can_signal = kr_sys_can_signal(*fd);
#if defined(__APPLE__)
    /* If it is only open here, it can leave the signal out for ever, and writing takes no more calls. */
    struct stat st;
    struct stat own;
    bool is_own = *can_signal && fstat(*fd, &st) == 0;
    for (int i = 0; i <= 2 && is_own; i++) {
        is_own = fstat(i, &own) != 0 || own.st_dev != st.st_dev || own.st_ino != st.st_ino;
    }
    if (is_own && fcntl(*fd, F_SETNOSIGPIPE, 1) == 0) *can_signal = false;
#endif
    return 0;
}

/* Makes a file, or empties the one that is there. Every write goes to the end of the file,
 * wherever that is by then, so it never leaves a hole after `kr_fs_resize`, and two programs
 * that write to the same file do not overwrite each other. */
KR_UNUSED static int kr_fs_create(KrStrView path, int* fd, bool* can_signal) {
    *fd = -1;
    return kr_fs_open_out(path, O_WRONLY | O_CREAT | O_TRUNC | O_APPEND, fd, can_signal);
}

/* Opens a file to read it from its start and to add to its end, and makes it first if needed.
 * It is only open for writing if this user may not read it, and for a pipe: with a reader of
 * its own, the program would never notice that the other one has gone. A pipe has to be known
 * before it is opened, because whoever waits for it takes the first close for the end. */
KR_UNUSED static int kr_fs_open_append(KrStrView path, int* fd, bool* can_signal) {
    const int flags = O_CREAT | O_APPEND;
    *fd = -1;
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    struct stat st;
    bool only_write = stat((const char*)name.ptr, &st) == 0 && S_ISFIFO(st.st_mode);
    kr_str_drop(&name);
    err = only_write ? EACCES : kr_fs_open_out(path, O_RDWR | flags, fd, can_signal);
    return err == EACCES ? kr_fs_open_out(path, O_WRONLY | flags, fd, can_signal) : err;
}

/* What went wrong in the last call, or `text` if the file is only open for `other`. For that,
 * the system only says that the number is no good. */
KR_UNUSED static int kr_fs_error(int fd, int other, int text) {
    int err = errno;
    if (err != EBADF && err != EINVAL) return err;
    int flags = fcntl(fd, F_GETFL);
    return flags >= 0 && (flags & O_ACCMODE) == other ? text : err;
}

/* Adds to the end of the file, in the same way as `print` and `os.output()` write. After an
 * error, part of the data can be there. If nobody reads the pipe any more, that is an error too. */
KR_UNUSED static int kr_fs_write_more(int fd, bool can_signal, KrStrView data) {
    struct iovec part = {(uint8_t*)(uintptr_t)data.ptr, data.len};
    bool held = kr_sys_hold_sigpipe(fd, can_signal);
    int err = kr_out_all(fd, &part, 1);
    kr_sys_let_sigpipe(fd, held);
    if (err == 0) return 0;
    errno = err;
    return kr_fs_error(fd, O_RDONLY, KR_ERR_ONLY_READS);
}

/* Afterwards, the file has `size` bytes. What was more is gone, and what was missing is zero. */
KR_UNUSED static int kr_fs_resize(int fd, size_t size) {
    if (size > (size_t)INT64_MAX) return EFBIG;
    while (ftruncate(fd, (off_t)size) != 0) {
        if (errno != EINTR) return kr_fs_error(fd, O_RDONLY, KR_ERR_ONLY_READS);
    }
    return 0;
}

/* Waits until everything that was written is on the disk. */
KR_UNUSED static int kr_fs_sync(int fd) {
    for (;;) {
#if defined(__APPLE__)
        /* There, `fsync` only gives the data to the disk, which may keep it in a memory of its
         * own for a while. Some disks of the network and /dev/null only know that one. */
        if (fcntl(fd, F_FULLFSYNC) == 0) return 0;
        if (errno == EINTR) continue;
        if (errno != ENOTSUP && errno != ENOTTY && errno != EINVAL && errno != ENODEV) return errno;
#endif
        if (fsync(fd) == 0) return 0;
        if (errno != EINTR) return errno;
    }
}

/* How much room a piece gets if nobody knows how much is left. */
#define KR_FS_PIECE ((size_t)1 << 20)

/* Adds the next bytes of the file to the end of `to`, at most `most`. It can be fewer, also
 * before the end. Only at the end, `*got` is 0. A character of a text can be cut in two.
 * After an error, `to` has the same bytes as before. */
KR_UNUSED static int kr_fs_read_next(int fd, KrStr* to, size_t most, size_t* got) {
    *got = 0;
    if (most == 0) return EINVAL; /* 0 bytes would look like the end */
    if (most > KR_FS_PIECE) { /* no more room than there are bytes in the file */
        struct stat st;
        off_t at = lseek(fd, 0, SEEK_CUR);
        size_t room = KR_FS_PIECE;
        if (at >= 0 && fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size - at > (off_t)room) {
            room = (size_t)(st.st_size - at);
        }
        if (most > room) most = room;
    }
    if (most > KR_SYS_MOST) most = KR_SYS_MOST;
    kr_text_reserve(to, most);
    ssize_t n = kr_sys_read(fd, to->ptr + to->len, most);
    if (n < 0) return kr_fs_error(fd, O_WRONLY, KR_ERR_ONLY_WRITES);
    to->len += (size_t)n;
    *got = (size_t)n;
    return 0;
}

KR_UNUSED static int kr_fs_put(KrStrView path, KrStrView data, int flags) {
    int fd;
    int err = kr_fs_open(path, O_WRONLY | O_CREAT | flags, &fd);
    if (err != 0) return err;
    bool held = kr_sys_hold_sigpipe(fd, kr_sys_can_signal(fd));
    err = kr_sys_write_all(fd, data);
    kr_sys_let_sigpipe(fd, held);
    /* Some disks only report a failed write here. Never close twice: the number
     * may already belong to a file that another thread opened. */
    if (close(fd) != 0 && err == 0 && errno != EINTR) err = errno;
    return err;
}

/* Makes the file, or replaces everything in it. If this fails halfway, part of
 * the new data is left. To always have a whole file, write another file and then
 * use `kr_fs_rename`. */
KR_UNUSED static int kr_fs_write(KrStrView path, KrStrView data) {
    return kr_fs_put(path, data, O_TRUNC);
}

/* Adds to the end of the file, and makes it first if needed. */
KR_UNUSED static int kr_fs_append(KrStrView path, KrStrView data) {
    return kr_fs_put(path, data, O_APPEND);
}

/* Makes an empty file that only this user can open, from its first moment on. If there already is something with this
 * name, also a link, the error is EEXIST. */
KR_UNUSED static int kr_fs_make_private(KrStrView path) {
    int fd;
    int err = kr_fs_open_as(path, O_WRONLY | O_CREAT | O_EXCL, 0600, &fd);
    if (err == 0) close(fd);
    return err;
}

KR_UNUSED static int kr_fs_copy_rest(int from, int to) {
    const size_t most = (size_t)128 << 10;
    KrStr part = {NULL, 0, 0};
    int err = 0;
    kr_text_reserve(&part, most);
    while (err == 0) {
        ssize_t n = kr_sys_read(from, part.ptr, most);
        if (n == 0) break;
        err = n < 0 ? errno : kr_sys_write_all(to, (KrStrView){part.ptr, (size_t)n});
    }
    kr_str_drop(&part);
    return err;
}

/* Copies what is in a file, a part at a time, so the file can be larger than the memory. It
 * replaces everything in `to`. If `to` is new, it gets the same permissions, so a program
 * can still be started. If both are the same file, also through a link, the error is
 * KR_ERR_SAME_FILE and nothing changes. If it fails halfway, part of the new data is left,
 * as for `kr_fs_write`. */
KR_UNUSED static int kr_fs_copy_file(KrStrView from, KrStrView to) {
    int in;
    int out = -1;
    struct stat a;
    struct stat b;
    /* Without O_NONBLOCK, opening a named pipe would wait for somebody who writes. */
    int err = kr_fs_open(from, O_RDONLY | O_NONBLOCK, &in);
    if (err != 0) return err;
    if (fstat(in, &a) != 0) err = errno;
    else if (!S_ISREG(a.st_mode)) err = S_ISDIR(a.st_mode) ? EISDIR : EINVAL;
    if (err == 0) err = kr_fs_open_as(to, O_WRONLY | O_CREAT, a.st_mode & 0777, &out);
    if (err == 0 && fstat(out, &b) != 0) err = errno;
    if (err == 0 && a.st_dev == b.st_dev && a.st_ino == b.st_ino) err = KR_ERR_SAME_FILE;
    /* Not earlier, or a file would be empty before it is copied onto itself. */
    while (err == 0 && S_ISREG(b.st_mode) && ftruncate(out, 0) != 0) {
        if (errno != EINTR) err = errno;
    }
    if (err == 0) {
        bool held = kr_sys_hold_sigpipe(out, kr_sys_can_signal(out));
        err = kr_fs_copy_rest(in, out);
        kr_sys_let_sigpipe(out, held);
    }
    close(in);
    if (out >= 0 && close(out) != 0 && err == 0 && errno != EINTR) err = errno;
    return err;
}

/* ---- About a path ---- */

typedef enum KrFsKind { KR_FS_FILE, KR_FS_FOLDER, KR_FS_LINK, KR_FS_OTHER } KrFsKind;

typedef struct KrFsInfo {
    KrFsKind kind;
    uint64_t size;
    int64_t modified_ms; /* since 1970, like `kr_time_now_ms` */
    uint32_t mode;       /* the permissions, such as 0644, see `kr_fs_chmod` */
    bool is_symlink;     /* the path itself is a link, also if it was followed */
} KrFsInfo;

/* With `follow`, a link gives what it points to. Without, the link itself. */
KR_UNUSED static int kr_fs_info(KrStrView path, bool follow, KrFsInfo* out) {
    *out = (KrFsInfo){KR_FS_OTHER, 0, 0, 0, false};
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    struct stat st;
    const char* p = (const char*)name.ptr;
    if (lstat(p, &st) != 0) err = errno;
    bool link = err == 0 && S_ISLNK(st.st_mode);
    if (link && follow && stat(p, &st) != 0) err = errno;
    kr_str_drop(&name);
    if (err != 0) return err;
#if defined(__APPLE__)
    struct timespec t = st.st_mtimespec;
#else
    struct timespec t = st.st_mtim;
#endif
    out->kind = S_ISREG(st.st_mode)   ? KR_FS_FILE
                : S_ISDIR(st.st_mode) ? KR_FS_FOLDER
                : S_ISLNK(st.st_mode) ? KR_FS_LINK
                                      : KR_FS_OTHER;
    out->size = (uint64_t)st.st_size;
    out->modified_ms = (int64_t)t.tv_sec * 1000 + t.tv_nsec / 1000000;
    out->mode = (uint32_t)(st.st_mode & 07777);
    out->is_symlink = link;
    return 0;
}

/* Sets the permissions, such as 0755 for a program that everybody may start. For a link,
 * those of what it points to. */
KR_UNUSED static int kr_fs_chmod(KrStrView path, uint32_t mode) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    if (mode > 07777) err = EINVAL;
    else if (chmod((const char*)name.ptr, (mode_t)mode) != 0) err = errno;
    kr_str_drop(&name);
    return err;
}

/* The full path, without links, "." and "..". The path has to exist. A server that
 * sends files compares this with its own folder, so a request cannot leave it. */
KR_UNUSED static int kr_fs_real_path(KrStrView path, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    char* full = realpath((const char*)name.ptr, NULL);
    err = full == NULL ? errno : kr_sys_text(full, out);
    free(full); /* from C's own malloc */
    kr_str_drop(&name);
    return err;
}

/* ---- Folders ---- */

KR_UNUSED static int kr_fs_by_name(const void* a, const void* b) {
    int64_t r = kr_str_cmp(*(const KrStr*)a, *(const KrStr*)b);
    return (r > 0) - (r < 0);
}

/* The names in a folder, sorted, without "." and "..". The system gives them in
 * any order, and a program should do the same thing on every run. */
KR_UNUSED static int kr_fs_list(KrStrView path, KrStrs* out) {
    *out = (KrStrs){NULL, 0, 0};
    int fd;
    int err = kr_fs_open(path, O_RDONLY | O_DIRECTORY, &fd);
    if (err != 0) return err;
    DIR* dir = fdopendir(fd);
    if (dir == NULL) {
        err = errno;
        close(fd);
        return err;
    }
    for (;;) {
        kr_errno_set(0);
        const struct dirent* entry = readdir(dir);
        if (entry == NULL) {
            err = errno;
            break;
        }
        const char* name = entry->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) continue;
        KrStr text;
        err = kr_sys_text(name, &text);
        if (err != 0) break;
        kr_strs_add(out, text);
    }
    closedir(dir);
    if (err != 0) kr_strs_drop(out);
    if (out->len > 1) qsort(out->data, out->len, sizeof(KrStr), kr_fs_by_name);
    return err;
}

KR_UNUSED static int kr_fs_make_folder(KrStrView path) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    if (mkdir((const char*)name.ptr, 0777) != 0) err = errno;
    kr_str_drop(&name);
    return err;
}

/* Also makes the folders above it. It is fine if they are all there already. */
KR_UNUSED static int kr_fs_make_folders(KrStrView path) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    for (size_t i = 0; i <= name.len && err == 0; i++) {
        if (i < name.len && (name.ptr[i] != '/' || i == 0)) continue;
        uint8_t next = name.ptr[i];
        name.ptr[i] = 0;
        struct stat st;
        const char* p = (const char*)name.ptr;
        if (mkdir(p, 0777) != 0) {
            err = errno;
            if (stat(p, &st) == 0 && S_ISDIR(st.st_mode)) err = 0;
        }
        name.ptr[i] = next;
    }
    kr_str_drop(&name);
    return err;
}

/* Makes a new, empty folder that only this user can open, and gives its path. */
KR_UNUSED static int kr_fs_make_temp_folder(KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    const char* parent = getenv("TMPDIR");
    if (parent == NULL || parent[0] == 0) parent = "/tmp";
    size_t len = strlen(parent);
    while (len > 0 && parent[len - 1u] == '/') len--;
    KrStrView folder = kr_strview_lit(parent, len);
    if (!kr_utf8_valid(folder)) return KR_ERR_NOT_TEXT; /* before it makes anything */
    KrStr path = {NULL, 0, 0};
    kr_text_add(&path, folder);
    kr_text_add(&path, kr_strview_lit("/kraken-XXXXXX\0", 15));
    int err = mkdtemp((char*)path.ptr) == NULL ? errno : kr_sys_text((const char*)path.ptr, out);
    kr_str_drop(&path);
    return err;
}

/* ---- Changing paths ---- */

/* Makes a link at `path`. A `target` that is not a full path starts at the folder of the
 * link, not at the current folder. It does not have to exist. */
KR_UNUSED static int kr_fs_symlink(KrStrView target, KrStrView path) {
    KrStr a;
    KrStr b;
    int err = kr_sys_name(target, &a);
    if (err != 0) return err;
    err = kr_sys_name(path, &b);
    if (err == 0 && symlink((const char*)a.ptr, (const char*)b.ptr) != 0) err = errno;
    kr_str_drop(&a);
    kr_str_drop(&b);
    return err;
}

/* What a link points to, just as it was given to `kr_fs_symlink`. If the path is no link,
 * the error is EINVAL. */
KR_UNUSED static int kr_fs_read_link(KrStrView path, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    KrStr target = {NULL, 0, 0};
    for (size_t room = 256;; room *= 2u) {
        kr_text_reserve(&target, room);
        ssize_t n = readlink((const char*)name.ptr, (char*)target.ptr, room);
        if (n < 0) {
            err = errno;
            break;
        }
        if ((size_t)n == room) continue; /* there can be more */
        target.ptr[n] = 0;
        err = kr_sys_text((const char*)target.ptr, out);
        break;
    }
    kr_str_drop(&target);
    kr_str_drop(&name);
    return err;
}

/* Deletes a file, a link (not what it points to) or an empty folder. */
KR_UNUSED static int kr_fs_remove(KrStrView path) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    if (remove((const char*)name.ptr) != 0) err = errno;
    /* Some systems use this for a folder that is not empty. */
    if (err == EEXIST) err = ENOTEMPTY;
    kr_str_drop(&name);
    return err;
}

/* ---- Deleting a folder with everything in it ----
 *
 * While this runs, somebody else could replace a folder with a link to another one. So it
 * never uses the path of anything inside. It opens each folder from the one above it, and
 * does not follow links. To go back up, it opens "..", and checks that this is the folder
 * it came from.
 *
 * Only a few files are open at once, however deep the folders are, and the list of those
 * above is not on the stack. */

typedef struct KrFsLevel {
    dev_t dev; /* these two say which folder it is */
    ino_t ino;
    KrStrs folders; /* those in it that still have to go. The names can be any bytes, and
                     * end in a zero byte that `len` does not count. */
} KrFsLevel;

typedef struct KrFsLevels {
    KrFsLevel* data;
    size_t len;
    size_t cap;
} KrFsLevels;

/* Opens a folder in another one, but not through a link. */
KR_UNUSED static int kr_fs_open_in(int in, const char* name, int* fd) {
    do *fd = openat(in, name, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC);
    while (*fd < 0 && errno == EINTR);
    return *fd < 0 ? errno : 0;
}

/* Deletes a name in a folder. It is fine if it has already gone. */
KR_UNUSED static int kr_fs_unlink_in(int in, const char* name, bool folder) {
    if (unlinkat(in, name, folder ? AT_REMOVEDIR : 0) == 0 || errno == ENOENT) return 0;
    return errno == EEXIST ? ENOTEMPTY : errno;
}

/* The names in a folder: those of folders, and all others. */
KR_UNUSED static int kr_fs_split(int fd, KrStrs* folders, KrStrs* others) {
    int again = fcntl(fd, F_DUPFD_CLOEXEC, 0); /* because `closedir` closes it */
    if (again < 0) return errno;
    DIR* dir = fdopendir(again);
    if (dir == NULL) {
        int err = errno;
        close(again);
        return err;
    }
    int err = 0;
    while (err == 0) {
        kr_errno_set(0);
        const struct dirent* entry = readdir(dir);
        if (entry == NULL) {
            err = errno;
            break;
        }
        const char* name = entry->d_name;
        if (strcmp(name, ".") == 0 || strcmp(name, "..") == 0) continue;
        bool folder = entry->d_type == DT_DIR;
        if (entry->d_type == DT_UNKNOWN) { /* some disks do not say it here */
            struct stat st;
            if (fstatat(fd, name, &st, AT_SYMLINK_NOFOLLOW) == 0) folder = S_ISDIR(st.st_mode);
            else if (errno != ENOENT) err = errno;
        }
        KrStr copy;
        kr_sys_name(kr_strview_lit(name, strlen(name)), &copy);
        kr_strs_add(folder ? folders : others, copy);
    }
    closedir(dir);
    return err;
}

/* Deletes everything in this folder but the folders, and adds a level for those. */
KR_UNUSED static int kr_fs_enter(int fd, KrFsLevels* levels) {
    struct stat st;
    if (fstat(fd, &st) != 0) return errno;
    if (levels->len == levels->cap) {
        size_t cap = levels->cap == 0 ? 8u : levels->cap * 2u;
        levels->data = (KrFsLevel*)kr_xrealloc(levels->data, levels->cap * sizeof(KrFsLevel),
                                               cap * sizeof(KrFsLevel));
        levels->cap = cap;
    }
    KrFsLevel* level = &levels->data[levels->len++];
    *level = (KrFsLevel){st.st_dev, st.st_ino, {NULL, 0, 0}};
    /* First all names, because some disks leave out names if it deletes while it reads. */
    KrStrs others = {NULL, 0, 0};
    int err = kr_fs_split(fd, &level->folders, &others);
    for (size_t i = 0; i < others.len && err == 0; i++) {
        err = kr_fs_unlink_in(fd, (const char*)others.data[i].ptr, false);
    }
    kr_strs_drop(&others);
    return err;
}

/* Deletes everything in the open folder, and closes it. */
KR_UNUSED static int kr_fs_empty(int fd) {
    KrFsLevels levels = {NULL, 0, 0};
    int err = kr_fs_enter(fd, &levels);
    while (err == 0) {
        KrStrs* folders = &levels.data[levels.len - 1u].folders;
        int next = -1;
        if (folders->len > 0) {
            const char* name = (const char*)folders->data[folders->len - 1u].ptr;
            err = kr_fs_open_in(fd, name, &next);
            if (err == 0) {
                err = kr_fs_enter(next, &levels);
                KrFsLevel* level = &levels.data[levels.len - 1u];
                if (err == 0 && level->folders.len > 0) {
                    close(fd);
                    fd = next;
                    continue;
                }
                close(next);
                if (err != 0) break;
                /* It is empty now, so there is no need to go in and find the way back. The
                 * rights of the folder may not even allow that. */
                kr_strs_drop(&level->folders);
                folders = &levels.data[--levels.len - 1u].folders;
                err = kr_fs_unlink_in(fd, name, true);
            } else if (err == ENOENT) {
                err = 0; /* in the meantime, it has gone */
            } else if (err == ENOTDIR || err == ELOOP) {
                err = kr_fs_unlink_in(fd, name, false); /* or something else has its name */
            } else if (err == EACCES && kr_fs_unlink_in(fd, name, true) == 0) {
                err = 0; /* nobody may look into it, but it was empty */
            }
        } else {
            if (levels.len == 1) break;
            err = kr_fs_open_in(fd, "..", &next);
            if (err != 0) break;
            close(fd);
            fd = next;
            kr_strs_drop(folders);
            const KrFsLevel* above = &levels.data[--levels.len - 1u];
            struct stat st;
            if (fstat(fd, &st) != 0) err = errno;
            else if (st.st_dev != above->dev || st.st_ino != above->ino) err = EBUSY; /* moved */
            folders = &levels.data[levels.len - 1u].folders;
            if (err == 0) err = kr_fs_unlink_in(fd, (const char*)folders->data[folders->len - 1u].ptr, true);
        }
        if (err == 0) kr_str_drop(&folders->data[--folders->len]);
    }
    for (size_t i = 0; i < levels.len; i++) kr_strs_drop(&levels.data[i].folders);
    if (levels.data != NULL) kr_free(levels.data, levels.cap * sizeof(KrFsLevel));
    close(fd);
    return err;
}

/* Whether `kr_fs_remove_all` may delete this path. It does not look at the disk, so a test
 * can ask about "/". It also takes away the slashes at the end, because with those the
 * system would follow a link. */
KR_UNUSED static int kr_fs_may_remove_all(KrStrView* path) {
    if (path->len == 0) return ENOENT;
    if (memchr(path->ptr, 0, path->len) != NULL) return KR_ERR_ZERO_BYTE;
    while (path->len > 0 && path->ptr[path->len - 1u] == '/') path->len--;
    size_t last = path->len;
    while (last > 0 && path->ptr[last - 1u] != '/') last--;
    KrStrView end = {path->ptr + last, path->len - last};
    bool bad = end.len == 0 || kr_strview_eq(end, kr_strview_lit(".", 1)) ||
               kr_strview_eq(end, kr_strview_lit("..", 2));
    return bad ? EINVAL : 0;
}

/* Deletes a folder with everything in it. It deletes links, but never what they point to.
 * That is also true if the path itself is a link. For a file it is the same as
 * `kr_fs_remove`. After an error, part of it can be gone.
 *
 * The first folder of the system, and a path that ends in "." or "..", are an error, and
 * nothing is deleted. Those are almost always a mistake, such as an empty name before a
 * slash. */
KR_UNUSED static int kr_fs_remove_all(KrStrView path) {
    KrStr name;
    int err = kr_fs_may_remove_all(&path);
    if (err == 0) err = kr_sys_name(path, &name);
    if (err != 0) return err;
    const char* p = (const char*)name.ptr;
    struct stat st;
    int fd;
    if (lstat(p, &st) != 0) {
        err = errno;
    } else if (S_ISDIR(st.st_mode)) {
        err = kr_fs_open_in(AT_FDCWD, p, &fd);
        if (err == 0) err = kr_fs_empty(fd);
        if (err == 0 || err == EACCES) {
            int last = kr_fs_unlink_in(AT_FDCWD, p, true);
            if (err == 0 || last == 0) err = last;
        }
    } else {
        err = kr_fs_unlink_in(AT_FDCWD, p, false);
    }
    kr_str_drop(&name);
    return err;
}

/* Moves a file or folder on the same disk. A file that is already at `to` is
 * replaced in one step, so other programs see either the old or the new one. */
KR_UNUSED static int kr_fs_rename(KrStrView from, KrStrView to) {
    KrStr a;
    KrStr b;
    int err = kr_sys_name(from, &a);
    if (err != 0) return err;
    err = kr_sys_name(to, &b);
    if (err == 0 && rename((const char*)a.ptr, (const char*)b.ptr) != 0) err = errno;
    kr_str_drop(&a);
    kr_str_drop(&b);
    return err;
}

#endif
