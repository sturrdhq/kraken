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

KR_UNUSED static int kr_fs_open(KrStrView path, int flags, int* fd) {
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    do *fd = open((const char*)name.ptr, flags | O_CLOEXEC, 0666);
    while (*fd < 0 && errno == EINTR);
    if (*fd < 0) err = errno;
    kr_str_drop(&name);
    return err;
}

/* ---- Whole files ---- */

/* Reads a file as bytes. A file of more than `max` bytes is an error, so a server
 * can protect its memory. SIZE_MAX means no limit. */
KR_UNUSED static int kr_fs_read(KrStrView path, size_t max, KrStr* out) {
    *out = (KrStr){NULL, 0, 0};
    int fd;
    int err = kr_fs_open(path, O_RDONLY, &fd);
    if (err != 0) return err;
    struct stat st;
    size_t size = 0;
    if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_size > 0) size = (size_t)st.st_size;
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

KR_UNUSED static int kr_fs_put(KrStrView path, KrStrView data, int flags) {
    int fd;
    int err = kr_fs_open(path, O_WRONLY | O_CREAT | flags, &fd);
    if (err != 0) return err;
    err = kr_sys_write_all(fd, data);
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

/* ---- About a path ---- */

typedef enum KrFsKind { KR_FS_FILE, KR_FS_FOLDER, KR_FS_LINK, KR_FS_OTHER } KrFsKind;

typedef struct KrFsInfo {
    KrFsKind kind;
    uint64_t size;
    int64_t modified_ms; /* since 1970, like `kr_time_now_ms` */
} KrFsInfo;

/* With `follow`, a link gives what it points to. Without, the link itself. */
KR_UNUSED static int kr_fs_info(KrStrView path, bool follow, KrFsInfo* out) {
    *out = (KrFsInfo){KR_FS_OTHER, 0, 0};
    KrStr name;
    int err = kr_sys_name(path, &name);
    if (err != 0) return err;
    struct stat st;
    const char* p = (const char*)name.ptr;
    if ((follow ? stat(p, &st) : lstat(p, &st)) != 0) err = errno;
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
    return 0;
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
    return kr_str_cmp(*(const KrStr*)a, *(const KrStr*)b);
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
