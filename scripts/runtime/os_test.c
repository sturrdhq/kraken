/* Checks src/runtime/sys.h, fs.h, os.h, clock.h and exec.h.
 *
 *   os_test fs           files and folders, in the current folder (must be empty)
 *   os_test clock        clocks, waiting and dates
 *   os_test args ...     print the arguments
 *   os_test env NAME     print one environment variable
 *   os_test lines MAX    print each line of the input
 *   os_test rest MAX     read all input, and print how much that was
 *   os_test text MAX     the same for text, after reading one line
 *   os_test here         the current folder (must be empty), all environment variables,
 *                        and the computer
 *   os_test ask          print a question and then the answer
 *   os_test exit CODE    end with this code
 *   os_test exec         run other programs, in the current folder (must be empty)
 *   os_test more_files   exec and threads again, after raising the limit of open files
 *   os_test starts       start programs in two ways at the same time
 *   os_test random       random bytes
 *   os_test closed       run a program while files 0, 1 and 2 are closed
 *   os_test interrupts   run fs and exec again while signals keep coming in
 *   os_test threads      run programs from many threads
 *   os_test child WHAT   what the exec tests run
 */
#define getrandom test_getrandom
#include "kraken_rt.h"
#undef getrandom
#include "text.h"
#include "sys.h"
#include <dirent.h>
static int test_openat(int in, const char* name, int flags);
static int test_unlinkat(int in, const char* name, int flags);
#define openat test_openat
#define unlinkat test_unlinkat
#include "fs.h"
#undef openat
#undef unlinkat
#include "os.h"
#include "clock.h"
#include "exec.h"
#include <sys/mman.h>
#include <sys/time.h>
#include <sys/utsname.h>
#if defined(__linux__)
#include <sys/syscall.h>
#endif

#define CHECK(ok, what)                                                                  \
    do {                                                                                 \
        if (!(ok)) {                                                                     \
            fprintf(stderr, "FAILED: %s (line %d, errno %d)\n", what, __LINE__, errno);  \
            exit(1);                                                                     \
        }                                                                                \
    } while (0)

/* So long go programs on that we do not want to wait for. If we did, it would take longer
 * than the second number. */
#define EXEC_LONG_MS 300000
#define EXEC_NOT_LONG_MS 250000

/* Writes the text as it is, without an end of the line. */
static void write_str(KrStr s) {
    if (s.len > 0) fwrite(s.ptr, 1, s.len, stdout);
}

static KrStrView view(const KrStr* s) { return kr_str_as_view(s); }

static KrStrView lit(const char* s) { return kr_strview_lit(s, strlen(s)); }

static bool is(KrStr s, const char* wanted) { return kr_strview_eq(view(&s), lit(wanted)); }

static int open_files(void) {
    int n = 0;
    for (int fd = 0; fd < 1024; fd++) n += fcntl(fd, F_GETFD) != -1;
    return n;
}

#if defined(__linux__)
/* 0: what the system says. 1: signals come in between, and it gives a few at a time.
 * 2: an old system, or a container that does not allow it. */
static int random_answers;
ssize_t test_getrandom(void* to, size_t len, unsigned flags) {
    static int calls;
    if (random_answers == 1 && calls++ % 2 == 0) {
        errno = EINTR;
        return -1;
    }
    if (random_answers == 2) {
        errno = ENOSYS;
        return -1;
    }
    return syscall(SYS_getrandom, to, random_answers == 1 && len > 5 ? 5 : len, flags);
}
#endif

/* ---- fs ---- */

static void check_file(const char* path, KrStrView wanted) {
    KrStr got;
    CHECK(kr_fs_read(lit(path), SIZE_MAX, &got) == 0, "read");
    CHECK(kr_strview_eq(view(&got), wanted), "the file has other contents");
    kr_str_drop(&got);
}

/* The system says another size than the file has: it grows or gets shorter while this reads it, or it says 0. */
static void wrong_sizes(void) {
    static const size_t lens[] = {1, 10, 4095, 4096, 4097, 9000, 100000};
    for (size_t i = 0; i < sizeof(lens) / sizeof(lens[0]); i++) {
        size_t len = lens[i];
        KrStr all = {NULL, 0, 0};
        for (size_t j = 0; j < len; j++) kr_text_add(&all, (KrStrView){(uint8_t[]){(uint8_t)(j % 251)}, 1});
        CHECK(kr_fs_write(lit("sized"), view(&all)) == 0, "write");
        const size_t sizes[] = {0, 1, len / 2, len - 1, len, len + 1, len * 3};
        for (size_t j = 0; j < sizeof(sizes) / sizeof(sizes[0]); j++) {
            for (size_t less = 0; less < 2; less++) {
                int fd = open("sized", O_RDONLY | O_CLOEXEC);
                KrStr got;
                int err = kr_sys_read_all(fd, sizes[j], len - less, &got);
                if (less) CHECK(err == KR_ERR_TOO_LARGE && got.ptr == NULL, "one byte more than allowed");
                else CHECK(err == 0 && kr_str_eq(got, all), "all of it, whatever the size says");
                /* A file that has the size it says needs no more memory than that. */
                if (!less && sizes[j] == len) CHECK(got.cap == len, "no byte too many");
                kr_str_drop(&got);
                close(fd);
            }
        }
        kr_str_drop(&all);
    }
    CHECK(kr_fs_remove(lit("sized")) == 0, "remove");
#if defined(__linux__)
    /* This one says 0 as well, and only answers the first read. What comes after that is lost. */
    char whole[4096];
    int fd = open("/proc/sys/net/ipv4/tcp_rmem", O_RDONLY | O_CLOEXEC);
    if (fd >= 0 && KR_SYS_MOST >= sizeof(whole)) {
        ssize_t n = read(fd, whole, sizeof(whole));
        CHECK(n > 16, "three numbers");
        check_file("/proc/sys/net/ipv4/tcp_rmem", (KrStrView){(uint8_t*)whole, (size_t)n});
    }
    if (fd >= 0) close(fd);
#endif
}

static void fs_files(void) {
    wrong_sizes();
    KrStr got;
    KrStr large = {NULL, 0, 0};
    for (int i = 0; i < 40000; i++) kr_text_add_char(&large, (uint32_t)(i % 5000 + 1));
    check_file("/dev/null", lit(""));
    CHECK(kr_fs_write(lit("a"), view(&large)) == 0, "write");
    check_file("a", view(&large));
    CHECK(kr_fs_read_text(lit("a"), SIZE_MAX, &got) == 0 && kr_str_eq(got, large), "read text");
    kr_str_drop(&got);
    CHECK(kr_fs_read(lit("a"), large.len, &got) == 0 && got.len == large.len, "exactly the most");
    kr_str_drop(&got);
    CHECK(kr_fs_read(lit("a"), large.len - 1, &got) == KR_ERR_TOO_LARGE && got.ptr == NULL, "one over");
    CHECK(kr_fs_write(lit("a"), lit("short")) == 0, "write again");
    check_file("a", lit("short"));
    CHECK(kr_fs_append(lit("a"), lit(" and more")) == 0, "append");
    check_file("a", lit("short and more"));
    CHECK(kr_fs_append(lit("new"), lit("made")) == 0, "append makes a file");
    check_file("new", lit("made"));
    CHECK(kr_fs_write(lit("empty"), lit("")) == 0, "write nothing");
    check_file("empty", lit(""));
    CHECK(kr_fs_read_text(lit("empty"), 0, &got) == 0 && got.len == 0, "read nothing");
    CHECK(kr_fs_write(lit("bytes"), kr_strview_lit("a\0\xff", 3)) == 0, "write bytes");
    check_file("bytes", kr_strview_lit("a\0\xff", 3));
    CHECK(kr_fs_read_text(lit("bytes"), SIZE_MAX, &got) == KR_ERR_NOT_TEXT && got.ptr == NULL, "not text");
    /* The start of a PNG. It has the bytes that programs for text like to change. */
    KrStr picture = {NULL, 0, 0};
    kr_text_add(&picture, kr_strview_lit("\x89PNG\r\n\x1a\n\0\0\0\rIHDR", 16));
    for (int i = 0; i < 300000; i++) kr_text_add(&picture, (KrStrView){(uint8_t[]){(uint8_t)(i ^ i >> 8)}, 1});
    CHECK(kr_fs_write(lit("bytes"), view(&picture)) == 0, "write a picture");
    check_file("bytes", view(&picture));
    CHECK(kr_fs_append(lit("bytes"), kr_strview_lit("\0\xc3", 2)) == 0, "append bytes");
    kr_text_add(&picture, kr_strview_lit("\0\xc3", 2));
    check_file("bytes", view(&picture));
    kr_str_drop(&picture);
    CHECK(kr_fs_read(lit("missing"), SIZE_MAX, &got) == ENOENT, "missing");
    CHECK(kr_fs_read(lit("."), SIZE_MAX, &got) == EISDIR && got.ptr == NULL, "read a folder");
    CHECK(kr_fs_write(lit("."), lit("x")) == EISDIR, "write a folder");
    CHECK(kr_fs_write(lit("missing/a"), lit("x")) == ENOENT, "write in a missing folder");
    CHECK(kr_fs_read(lit(""), SIZE_MAX, &got) == ENOENT, "empty path");
#if defined(__linux__)
    CHECK(kr_fs_write(lit("/dev/full"), lit("x")) == ENOSPC, "a full disk");
    /* The size of these is 0, but there is something in them. */
    CHECK(kr_fs_read(lit("/proc/self/status"), SIZE_MAX, &got) == 0 && got.len > 100, "/proc");
    kr_str_drop(&got);
    CHECK(kr_fs_read(lit("/proc/self/status"), 50, &got) == KR_ERR_TOO_LARGE, "/proc, too large");
#endif
    CHECK(kr_fs_read(lit("/dev/zero"), 1000000, &got) == KR_ERR_TOO_LARGE, "a file without an end");
    if (geteuid() != 0) {
        CHECK(chmod("new", 0) == 0, "chmod");
        CHECK(kr_err_kind(kr_fs_read(lit("new"), SIZE_MAX, &got)) == KR_KIND_DENIED, "not allowed");
    }
    CHECK(kr_fs_remove(lit("a")) == 0 && kr_fs_remove(lit("a")) == ENOENT, "remove");
    CHECK(kr_fs_remove(lit("new")) == 0 && kr_fs_remove(lit("empty")) == 0, "remove");
    CHECK(kr_fs_remove(lit("bytes")) == 0, "remove");
    kr_str_drop(&large);
}

static void fs_folders(void) {
    KrStrs names;
    KrStr got;
    KrFsInfo info;
    CHECK(kr_fs_list(lit("."), &names) == 0 && names.len == 0 && names.data == NULL, "empty folder");
    CHECK(kr_fs_make_folder(lit("d")) == 0 && kr_fs_make_folder(lit("d")) == EEXIST, "make");
    CHECK(kr_fs_make_folder(lit("x/y")) == ENOENT, "make in a missing folder");
    CHECK(kr_fs_make_folders(lit("d/one/two//three/")) == 0, "make all");
    CHECK(kr_fs_make_folders(lit("d/one/two/three")) == 0, "make all again");
    CHECK(kr_fs_make_folders(lit("/")) == 0, "make /");
    CHECK(kr_fs_make_folders(lit("")) == ENOENT, "make nothing");
    CHECK(kr_fs_info(lit("d/one/two/three"), true, &info) == 0 && info.kind == KR_FS_FOLDER, "info");
    CHECK(kr_fs_write(lit("d/file"), lit("12345")) == 0, "write");
    CHECK(kr_fs_make_folders(lit("d/file")) == EEXIST, "a file is in the way");
    CHECK(kr_fs_make_folders(lit("d/file/x")) != 0, "a file is in the way");
    CHECK(kr_err_kind(kr_fs_remove(lit("d"))) == KR_KIND_NOT_EMPTY, "remove a full folder");
    CHECK(kr_fs_list(lit("d/file"), &names) == ENOTDIR, "list a file");
    CHECK(kr_fs_list(lit("missing"), &names) == ENOENT, "list nothing");

    CHECK(kr_fs_info(lit("d/file"), true, &info) == 0, "info");
    int64_t age = kr_time_now_ms() - info.modified_ms;
    CHECK(info.kind == KR_FS_FILE && info.size == 5 && age > -5000 && age < 60000, "info of a file");
    CHECK(kr_fs_info(lit("missing"), true, &info) == ENOENT, "info of nothing");
    CHECK(kr_fs_info(lit("/dev/null"), true, &info) == 0 && info.kind == KR_FS_OTHER, "info of a device");
    CHECK(symlink("d/file", "link") == 0 && symlink("nowhere", "broken") == 0, "symlink");
    mode_t usual = umask(0);
    struct stat own;
    CHECK(kr_fs_make_private(lit("private")) == 0 && stat("private", &own) == 0 && (own.st_mode & 07777) == 0600 &&
          own.st_size == 0, "a private file");
    umask(usual);
    CHECK(kr_fs_write(lit("private"), lit("x")) == 0 && kr_fs_make_private(lit("private")) == EEXIST, "it is there");
    check_file("private", lit("x"));
    CHECK(kr_fs_make_private(lit("broken")) == EEXIST && access("nowhere", F_OK) != 0, "not through a link");
    CHECK(unlink("private") == 0, "remove the private file");
    CHECK(kr_fs_info(lit("link"), true, &info) == 0 && info.kind == KR_FS_FILE, "follow");
    CHECK(kr_fs_info(lit("link"), false, &info) == 0 && info.kind == KR_FS_LINK, "do not follow");
    CHECK(kr_fs_info(lit("broken"), true, &info) == ENOENT, "follow a broken link");
    CHECK(kr_fs_info(lit("broken"), false, &info) == 0, "a broken link");

    KrStr here;
    CHECK(kr_fs_real_path(lit("."), &here) == 0 && here.ptr[0] == '/', "real path");
    CHECK(kr_fs_real_path(lit("d/one/../../link"), &got) == 0, "real path of a link");
    CHECK(kr_text_starts_with(view(&got), view(&here)) && kr_text_ends_with(view(&got), lit("/d/file")),
          "real path of a link");
    kr_str_drop(&got);
    kr_str_drop(&here);
    CHECK(kr_fs_real_path(lit("missing"), &got) == ENOENT && got.ptr == NULL, "real path of nothing");

    CHECK(kr_fs_remove(lit("link")) == 0 && kr_fs_remove(lit("broken")) == 0, "remove a link");
    check_file("d/file", lit("12345"));
    CHECK(kr_fs_write(lit("d/other"), lit("new")) == 0, "write");
    CHECK(kr_fs_rename(lit("d/other"), lit("d/file")) == 0, "rename over a file");
    check_file("d/file", lit("new"));
    CHECK(kr_fs_rename(lit("missing"), lit("d/file")) == ENOENT, "rename nothing");

    CHECK(kr_fs_make_folder(lit("many")) == 0, "make");
    for (int i = 0; i < 1000; i++) {
        char name[32];
        snprintf(name, sizeof(name), "many/%d\xc3\xa9", i * 7919 % 1000);
        CHECK(kr_fs_write(lit(name), lit("")) == 0, "write many");
    }
    CHECK(kr_fs_list(lit("many"), &names) == 0 && names.len == 1000, "list many");
    for (size_t i = 1; i < names.len; i++) {
        CHECK(kr_str_cmp(names.data[i - 1], names.data[i]) < 0, "the names are not sorted");
    }
    for (size_t i = 0; i < names.len; i++) {
        KrStr path = {NULL, 0, 0};
        kr_text_add(&path, lit("many/"));
        kr_text_add(&path, view(&names.data[i]));
        CHECK(kr_fs_remove(view(&path)) == 0, "remove many");
        kr_str_drop(&path);
    }
    kr_strs_drop(&names);
    /* One bad name between good ones. macOS does not allow such a name. */
    CHECK(kr_fs_write(lit("many/a"), lit("")) == 0, "write");
    FILE* f = fopen("many/\xff", "w");
    CHECK(kr_fs_write(lit("many/z"), lit("")) == 0, "write");
    if (f != NULL) {
        fclose(f);
        CHECK(kr_fs_list(lit("many"), &names) == KR_ERR_NOT_TEXT && names.data == NULL, "a bad name");
        CHECK(remove("many/\xff") == 0, "remove");
    }
    CHECK(kr_fs_remove(lit("many/a")) == 0 && kr_fs_remove(lit("many/z")) == 0, "remove");
    const char* const rest[] = {"many", "d/file", "d/one/two/three", "d/one/two", "d/one", "d"};
    for (size_t i = 0; i < 6; i++) CHECK(kr_fs_remove(lit(rest[i])) == 0, "remove the rest");
}

/* Makes a file of this size that takes no room on the disk. */
static void make_large(const char* path, uint64_t size) {
    int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
    CHECK(fd >= 0 && ftruncate(fd, (off_t)size) == 0, "ftruncate");
    close(fd);
}

static void fs_pieces(void) {
    KrStr all = {NULL, 0, 0};
    for (int i = 0; i < 40000; i++) kr_text_add_char(&all, (uint32_t)(i % 5000 + 1));
    CHECK(kr_fs_write(lit("p"), view(&all)) == 0, "write");
    size_t mosts[] = {1, 7, 4096, all.len - 1, all.len, all.len + 1, SIZE_MAX}; /* the last is "all" */
    int fd;
    size_t n;
    for (size_t i = KR_SYS_MOST < 1000; i < sizeof(mosts) / sizeof(mosts[0]); i++) {
        CHECK(kr_fs_open_read(lit("p"), &fd) == 0 && fd >= 0, "open");
        KrStr got = {NULL, 0, 0};
        kr_text_add(&got, lit("before"));
        do {
            size_t len = got.len;
            CHECK(kr_fs_read_next(fd, &got, mosts[i], &n) == 0, "the next piece");
            CHECK(n <= mosts[i] && got.len == len + n, "how much");
        } while (n > 0);
        CHECK(got.cap <= 3 * KR_FS_PIECE, "no more memory than it needs");
        CHECK(got.len == 6 + all.len && memcmp(got.ptr, "before", 6) == 0, "all of it");
        CHECK(memcmp(got.ptr + 6, all.ptr, all.len) == 0, "the same");
        CHECK(kr_fs_read_next(fd, &got, 10, &n) == 0 && n == 0, "it is still the end");
        CHECK(kr_fs_append(lit("p"), lit("!")) == 0, "it grows");
        CHECK(kr_fs_read_next(fd, &got, 10, &n) == 0 && n == 1, "so there is more");
        CHECK(got.ptr[got.len - 1] == '!', "the new one");
        n = 5;
        CHECK(kr_fs_read_next(fd, &got, 0, &n) == EINVAL && n == 0, "no room");
        CHECK(kr_fs_write(lit("p"), view(&all)) == 0, "write");
        kr_sys_close(&fd);
        n = 5;
        CHECK(fd == -1 && kr_fs_read_next(fd, &got, 10, &n) == EBADF && n == 0, "it is closed");
        kr_str_drop(&got);
    }
    fd = 5;
    CHECK(kr_fs_open_read(lit("missing"), &fd) == ENOENT && fd == -1, "missing");
    fd = 5;
    CHECK(kr_fs_open_read(lit("."), &fd) == EISDIR && fd == -1, "a folder");
    CHECK(kr_fs_remove(lit("p")) == 0, "remove");
    kr_str_drop(&all);
}

static void fs_holds(const char* path, const char* wanted) {
    KrStr got;
    CHECK(kr_fs_read(lit(path), SIZE_MAX, &got) == 0 && is(got, wanted), wanted);
    kr_str_drop(&got);
}

/* Waits for the end of `pid`. This test also runs with a signal every millisecond. */
static int how_it_ends(pid_t pid) {
    int status;
    pid_t ended;
    do ended = waitpid(pid, &status, 0);
    while (ended < 0 && errno == EINTR);
    CHECK(ended == pid, "waitpid");
    return status;
}

static void ends_well(pid_t pid, const char* what) {
    int status = how_it_ends(pid);
    if (status == 0) return;
    int code = WIFEXITED(status) ? WEXITSTATUS(status) : -1;
    fprintf(stderr, "FAILED: %s (code %d, signal %d)\n", what, code, WIFSIGNALED(status) ? WTERMSIG(status) : 0);
    exit(1);
}

/* Another process that waits for `pipe`, takes the first `len` bytes, and leaves. They can come in parts, because this test
 * also runs with writes of 7 bytes. If a signal interrupts whoever opens the other end, there is an end here before anything
 * has come. The code says what went wrong: 1 a read, 2 an end too early, 3 more than `len` bytes. */
static pid_t takes_from_pipe(size_t len) {
    pid_t pid = fork();
    if (pid != 0) return pid;
    char text[8];
    size_t all = 0;
    int fd = open("pipe", O_RDONLY);
    while (all < len) {
        ssize_t n = read(fd, text + all, sizeof(text) - all);
        if (n < 0) _exit(1);
        if (n == 0 && all > 0) _exit(2);
        if (n == 0) kr_time_sleep_ms(1);
        all += (size_t)n;
    }
    _exit(all == len ? 0 : 3);
}

static void fs_open_files(void) {
    int fd;
    int other;
    bool can_signal = false;
    size_t n;
    KrStr got = {NULL, 0, 0};
    CHECK(kr_fs_create(lit("o"), &fd, &can_signal) == 0 && fd >= 0, "create");
    CHECK(kr_fs_write_more(fd, false, lit("one")) == 0 && kr_fs_write_more(fd, false, lit("")) == 0, "write");
    CHECK(kr_fs_write_more(fd, false, lit(" two three")) == 0 && kr_fs_sync(fd) == 0, "write and sync");
    fs_holds("o", "one two three");
    CHECK(kr_fs_resize(fd, 3) == 0 && kr_fs_write_more(fd, false, lit("!")) == 0, "cut");
    fs_holds("o", "one!"); /* no hole where the rest was */
    CHECK(kr_fs_write(lit("o"), lit("new")) == 0 && kr_fs_write_more(fd, false, lit("er")) == 0, "somebody replaces it");
    fs_holds("o", "newer");
    CHECK(kr_fs_read_next(fd, &got, 9, &n) == KR_ERR_ONLY_WRITES && n == 0 && got.len == 0, "it only writes");
    CHECK(kr_fs_resize(fd, SIZE_MAX) == EFBIG, "too large");
    fs_holds("o", "newer");
    CHECK(kr_fs_create(lit("o"), &other, &can_signal) == 0, "create it again");
    fs_holds("o", "");
    CHECK(kr_fs_write_more(fd, false, lit("a")) == 0 && kr_fs_write_more(other, false, lit("b")) == 0, "both write");
    CHECK(kr_fs_write_more(fd, false, lit("c")) == 0, "and the first again");
    fs_holds("o", "abc");
    kr_sys_close(&other);
    kr_sys_close(&fd);

    /* For both. */
    CHECK(kr_fs_open_append(lit("o"), &fd, &can_signal) == 0, "open");
    CHECK(kr_fs_read_next(fd, &got, 2, &n) == 0 && n == 2 && is(got, "ab"), "it reads from the start");
    CHECK(kr_fs_write_more(fd, false, lit("de")) == 0, "it writes at the end");
    CHECK(kr_fs_read_next(fd, &got, 9, &n) == 0 && n == 0, "and goes on reading there");
    fs_holds("o", "abcde");
    CHECK(kr_fs_resize(fd, 7) == 0 && kr_fs_read_next(fd, &got, 9, &n) == 0 && n == 2, "it can also grow");
    CHECK(memcmp(got.ptr, "ab\0\0", 4) == 0, "with zeros");
    kr_sys_close(&fd);
    CHECK(kr_fs_open_append(lit("o2"), &fd, &can_signal) == 0 && kr_fs_write_more(fd, false, lit("x")) == 0, "a new one");
    kr_sys_close(&fd);
    fs_holds("o2", "x");

    CHECK(kr_fs_open_read(lit("o2"), &fd) == 0, "open");
    CHECK(kr_fs_write_more(fd, false, lit("y")) == KR_ERR_ONLY_READS, "it only reads");
    CHECK(kr_fs_resize(fd, 0) == KR_ERR_ONLY_READS, "it only reads");
    CHECK(kr_fs_write_more(fd, false, lit("")) == 0 && kr_fs_sync(fd) == 0, "nothing to do");
    kr_sys_close(&fd);
    fs_holds("o2", "x");
    CHECK(kr_fs_write_more(fd, false, lit("y")) == EBADF && kr_fs_resize(fd, 0) == EBADF, "it is closed");
    CHECK(kr_fs_sync(fd) == EBADF, "it is closed");

    if (geteuid() != 0) { /* that one may do everything */
        CHECK(kr_fs_chmod(lit("o2"), 0200) == 0, "chmod");
        CHECK(kr_fs_open_append(lit("o2"), &fd, &can_signal) == 0 && kr_fs_write_more(fd, false, lit("z")) == 0, "it may only write");
        CHECK(kr_fs_read_next(fd, &got, 9, &n) == KR_ERR_ONLY_WRITES, "and not read");
        kr_sys_close(&fd);
        CHECK(kr_fs_chmod(lit("o2"), 0400) == 0, "chmod");
        fs_holds("o2", "xz");
        CHECK(kr_fs_open_append(lit("o2"), &fd, &can_signal) == EACCES && fd == -1, "it may not write");
        CHECK(kr_fs_create(lit("o2"), &fd, &can_signal) == EACCES && fd == -1, "it may not write");
    }
    CHECK(kr_fs_open_append(lit("."), &fd, &can_signal) == EISDIR && fd == -1, "a folder");
    CHECK(kr_fs_create(lit("."), &fd, &can_signal) == EISDIR && fd == -1, "a folder");
    CHECK(kr_fs_create(lit("missing/o"), &fd, &can_signal) == ENOENT && fd == -1, "no folder");

    /* If it could read too, it would wait forever here for a reader that has gone. */
    int reader;
    CHECK(mkfifo("pipe", 0600) == 0 && (reader = open("pipe", O_RDONLY | O_NONBLOCK)) >= 0, "a pipe");
    CHECK(kr_fs_open_append(lit("pipe"), &fd, &can_signal) == 0, "a pipe");
    CHECK(kr_fs_write_more(fd, can_signal, lit("hi")) == 0, "into a pipe");
    CHECK((fcntl(fd, F_GETFL) & O_ACCMODE) == O_WRONLY, "it only writes");
    got.len = 0;
    CHECK(kr_fs_read_next(reader, &got, 9, &n) == 0 && is(got, "hi"), "out of the pipe");
    /* A full pipe that never waits: this waits until there is room. */
    CHECK(fcntl(fd, F_SETFL, O_NONBLOCK) == 0, "never wait");
    KrStr large = {NULL, 0, 0};
    kr_text_reserve(&large, 1 << 20);
    memset(large.ptr, 'x', large.len = 1 << 20);
    pid_t pid = fork();
    if (pid == 0) _exit(kr_fs_write_more(fd, can_signal, kr_str_as_view(&large)));
    kr_sys_close(&fd);
    CHECK(fcntl(reader, F_SETFL, 0) == 0, "wait");
    size_t all = 0;
    for (got.len = 0; kr_fs_read_next(reader, &got, 65536, &n) == 0 && n > 0; got.len = 0) all += n;
    ends_well(pid, "all of it goes through a full pipe");
    CHECK(all == large.len, "all of it goes through a full pipe");
    kr_str_drop(&large);
    close(reader);
    /* Whoever waits at the other end gets all of it, and no end before that. */
    pid = takes_from_pipe(2);
    kr_time_sleep_ms(50); /* then it waits */
    CHECK(kr_fs_open_append(lit("pipe"), &fd, &can_signal) == 0, "somebody waits for the pipe");
    CHECK(kr_fs_write_more(fd, can_signal, lit("hi")) == 0, "somebody waits for the pipe");
    ends_well(pid, "somebody waits for the pipe");
    /* That one has gone now. This is an error, and the signal for it does not end the program. */
    CHECK(kr_fs_write_more(fd, can_signal, lit("hi")) == EPIPE, "nobody reads the pipe");
    CHECK(kr_fs_write_more(fd, can_signal, lit("hi")) == EPIPE, "nobody reads the pipe, again");
    /* The same for the output of the program. But whatever else writes to it still gets the signal. */
    pid = fork();
    if (pid == 0) {
        int ends[2];
        if (pipe(ends) != 0 || dup2(ends[1], 1) != 1) _exit(1);
        if (kr_fs_open_append(lit("/dev/stdout"), &other, &can_signal) != 0 || !can_signal) _exit(2);
        if (kr_fs_write_more(other, can_signal, lit("hi")) != 0) _exit(3);
        close(ends[0]);
        if (kr_fs_write_more(other, can_signal, lit("hi")) != EPIPE) _exit(4);
        _exit(write(1, "hi", 2) == 2 ? 5 : 6);
    }
    int status = how_it_ends(pid);
    CHECK(WIFSIGNALED(status) && WTERMSIG(status) == SIGPIPE, "the output of the program");
    /* A reader that only takes the start of it. The pipe is closed in between, so nothing old is in it. */
    kr_sys_close(&fd);
    kr_text_reserve(&large, 1 << 20);
    memset(large.ptr, 'x', large.len = 1 << 20);
    CHECK(kr_fs_write(lit("o"), kr_str_as_view(&large)) == 0, "a large file");
    for (int way = 0; way < 3; way++) {
        pid = takes_from_pipe(8);
        int err = way == 0   ? kr_fs_write(lit("pipe"), kr_str_as_view(&large))
                  : way == 1 ? kr_fs_append(lit("pipe"), kr_str_as_view(&large))
                             : kr_fs_copy_file(lit("o"), lit("pipe"));
        CHECK(err == EPIPE, "the reader goes away");
        ends_well(pid, way == 0 ? "the reader of write" : way == 1 ? "the reader of append" : "the reader of copy_file");
    }
    kr_str_drop(&large);
#if defined(__linux__)
    CHECK(kr_fs_create(lit("/dev/full"), &fd, &can_signal) == 0, "a full disk");
    CHECK(kr_fs_write_more(fd, false, lit("x")) == ENOSPC, "a full disk");
    kr_sys_close(&fd);
#endif
    kr_str_drop(&got);
    CHECK(kr_fs_remove(lit("o")) == 0 && kr_fs_remove(lit("o2")) == 0 && kr_fs_remove(lit("pipe")) == 0, "remove");
}

static void fs_whole(void) {
    KrStr got;
    CHECK(kr_fs_write(lit("w"), lit("caf\xc3\xa9")) == 0, "write");
    CHECK(kr_fs_read(lit("w"), SIZE_MAX, &got) == 0 && is(got, "caf\xc3\xa9"), "bytes");
    kr_str_drop(&got);
    CHECK(kr_fs_read_text(lit("w"), SIZE_MAX, &got) == 0 && is(got, "caf\xc3\xa9"), "text");
    kr_str_drop(&got);
    CHECK(kr_fs_write(lit("w"), lit("caf\xc3")) == 0, "write");
    CHECK(kr_fs_read_text(lit("w"), SIZE_MAX, &got) == KR_ERR_NOT_TEXT && got.ptr == NULL, "not text");
    CHECK(kr_fs_read(lit("missing"), SIZE_MAX, &got) == ENOENT && got.ptr == NULL, "missing");
    CHECK(kr_fs_read(lit("."), SIZE_MAX, &got) == EISDIR && got.ptr == NULL, "a folder");
    size_t memory = kr_sys_memory();
    CHECK(memory >= (size_t)1 << 28 && memory < (size_t)1 << 50, "the memory of this computer");
    make_large("w", (uint64_t)memory / 2 + 1);
    CHECK(kr_fs_read(lit("w"), SIZE_MAX, &got) == KR_ERR_TOO_LARGE && got.ptr == NULL, "too large");
    CHECK(kr_fs_read_text(lit("w"), SIZE_MAX, &got) == KR_ERR_TOO_LARGE && got.ptr == NULL, "too large");
    if (KR_SYS_MOST > 1000) { /* or it takes very long */
        size_t size = KR_READ_UNKNOWN_MOST + 1000000;
        size_t n;
        int fd;
        make_large("w", size);
        CHECK(kr_fs_open_read(lit("w"), &fd) == 0, "open");
        CHECK(kr_fs_read_next(fd, &got, 5, &n) == 0 && n == 5, "a small piece");
        CHECK(kr_fs_read_next(fd, &got, SIZE_MAX, &n) == 0 && n == size - 5, "the rest in one piece");
        CHECK(got.len == size && got.cap < size + size / 4, "no more memory than that");
        kr_str_drop(&got);
        kr_sys_close(&fd);
        CHECK(kr_fs_append(lit("w"), lit("end")) == 0, "append");
        CHECK(kr_fs_read_text(lit("w"), SIZE_MAX, &got) == 0 && got.len == size + 3, "a large file");
        CHECK(memcmp(got.ptr + size, "end", 3) == 0 && got.cap < size + size / 4, "no more memory");
        kr_str_drop(&got);
        CHECK(kr_fs_read(lit("w"), KR_READ_UNKNOWN_MOST, &got) == KR_ERR_TOO_LARGE, "an own limit");
        CHECK(kr_fs_read(lit("/dev/zero"), SIZE_MAX, &got) == KR_ERR_TOO_LARGE, "a file without an end");
    }
    CHECK(kr_fs_remove(lit("w")) == 0, "remove");
}

static void fs_names(void) {
    KrStrView bad = kr_strview_lit("file\0.png", 9);
    int number;
    bool can_signal;
    KrStr got;
    KrStrs names;
    KrFsInfo info;
    int results[] = {
        kr_fs_read(bad, SIZE_MAX, &got),  kr_fs_read_text(bad, SIZE_MAX, &got),
        kr_fs_write(bad, lit("x")),       kr_fs_append(bad, lit("x")),
        kr_fs_info(bad, true, &info),     kr_fs_real_path(bad, &got),
        kr_fs_list(bad, &names),          kr_fs_make_folder(bad),
        kr_fs_make_folders(bad),          kr_fs_remove(bad),
        kr_fs_rename(bad, lit("x")),      kr_fs_rename(lit("x"), bad),
        kr_fs_copy_file(bad, lit("x")),   kr_fs_remove_all(bad),
        kr_fs_chmod(bad, 0700),           kr_fs_read_link(bad, &got),
        kr_fs_symlink(bad, lit("x")),     kr_fs_symlink(lit("x"), bad),
        kr_fs_open_read(bad, &number),    kr_fs_create(bad, &number, &can_signal),
        kr_fs_open_append(bad, &number, &can_signal),
    };
    for (size_t i = 0; i < sizeof(results) / sizeof(results[0]); i++) {
        CHECK(results[i] == KR_ERR_ZERO_BYTE, "a zero byte in a name");
    }
    CHECK(kr_fs_list(lit("."), &names) == 0 && names.len == 0, "something was made");

    KrStr one;
    KrStr two;
    struct stat st;
    CHECK(kr_fs_make_temp_folder(&one) == 0 && kr_fs_make_temp_folder(&two) == 0, "temp folder");
    CHECK(!kr_str_eq(one, two), "the same temp folder twice");
    KrStr name;
    CHECK(kr_sys_name(view(&one), &name) == 0 && stat((char*)name.ptr, &st) == 0, "temp folder");
    CHECK((st.st_mode & 0777) == 0700, "others can open the temp folder");
    kr_str_drop(&name);
    CHECK(kr_fs_remove(view(&one)) == 0 && kr_fs_remove(view(&two)) == 0, "remove temp folders");
    kr_str_drop(&one);
    kr_str_drop(&two);

    char longer[400];
    memset(longer, 'x', sizeof(longer));
    int err = kr_fs_write(kr_strview_lit(longer, sizeof(longer)), lit(""));
    CHECK(kr_err_kind(err) == KR_KIND_BAD_NAME, "a name that is too long");
    int fd;
    CHECK(kr_fs_open(lit("."), O_RDONLY, &fd) == 0, "open");
    CHECK((fcntl(fd, F_GETFD) & FD_CLOEXEC) != 0, "other programs would get this file");
    close(fd);
}

static uint32_t mode_of(const char* path) {
    KrFsInfo info;
    CHECK(kr_fs_info(lit(path), true, &info) == 0, "info");
    return info.mode;
}

static void fs_copies(void) {
    KrStr large = {NULL, 0, 0};
    for (int i = 0; i < 400000; i++) kr_text_add(&large, (KrStrView){(uint8_t[]){(uint8_t)(i ^ i >> 8)}, 1});
    CHECK(kr_fs_write(lit("a"), view(&large)) == 0 && chmod("a", 0750) == 0, "write");
    CHECK(kr_fs_copy_file(lit("a"), lit("b")) == 0, "copy");
    check_file("b", view(&large));
    CHECK(mode_of("b") == 0750, "the copy of a program cannot be started");
    /* Onto a file that is there: all of it goes, but not its permissions. */
    CHECK(kr_fs_write(lit("c"), lit("short")) == 0 && chmod("c", 0600) == 0, "write");
    CHECK(kr_fs_copy_file(lit("c"), lit("b")) == 0 && mode_of("b") == 0750, "copy over a longer file");
    check_file("b", lit("short"));
    CHECK(kr_fs_copy_file(lit("a"), lit("c")) == 0 && mode_of("c") == 0600, "copy over a shorter file");
    check_file("c", view(&large));
    /* A new copy of a secret file is as secret from the start. */
    CHECK(kr_fs_copy_file(lit("c"), lit("d")) == 0 && mode_of("d") == 0600, "copy a secret file");
    CHECK(chmod("c", 0400) == 0 && kr_fs_remove(lit("d")) == 0, "chmod");
    CHECK(kr_fs_copy_file(lit("c"), lit("d")) == 0 && mode_of("d") == 0400, "copy a file that cannot change");
    check_file("d", view(&large));
    CHECK(kr_fs_write(lit("empty"), lit("")) == 0 && kr_fs_copy_file(lit("empty"), lit("b")) == 0, "copy nothing");
    check_file("b", lit(""));

    /* Onto itself, in all ways. Nothing may be lost. */
    CHECK(symlink("a", "link") == 0 && link("a", "same") == 0, "links");
    const char* const same[][2] = {{"a", "a"}, {"a", "./a"}, {"a", "link"}, {"link", "a"}, {"same", "a"}};
    for (size_t i = 0; i < sizeof(same) / sizeof(same[0]); i++) {
        CHECK(kr_fs_copy_file(lit(same[i][0]), lit(same[i][1])) == KR_ERR_SAME_FILE, "a file onto itself");
        check_file("a", view(&large));
    }

    CHECK(kr_fs_make_folder(lit("f")) == 0 && mkfifo("pipe", 0600) == 0, "make");
    CHECK(kr_fs_copy_file(lit("f"), lit("new")) == EISDIR, "copy a folder");
    CHECK(kr_fs_copy_file(lit("missing"), lit("new")) == ENOENT, "copy nothing");
    CHECK(kr_fs_copy_file(lit("pipe"), lit("new")) == EINVAL, "copy a pipe");
    CHECK(kr_fs_copy_file(lit("a"), lit("f")) == EISDIR, "copy over a folder");
    CHECK(kr_fs_copy_file(lit("a"), lit("f/x/y")) == ENOENT, "copy into a missing folder");
    CHECK(access("new", F_OK) != 0, "it made a file before it looked");
    CHECK(kr_fs_copy_file(lit("a"), lit("/dev/null")) == 0, "copy to a device");
#if defined(__linux__)
    CHECK(kr_fs_copy_file(lit("a"), lit("/dev/full")) == ENOSPC, "a full disk");
    /* The size of this one is 0, but there is something in it. */
    KrStr got;
    CHECK(kr_fs_copy_file(lit("/proc/self/status"), lit("new")) == 0, "copy from /proc");
    CHECK(kr_fs_read(lit("new"), SIZE_MAX, &got) == 0 && got.len > 100, "copy from /proc");
    kr_str_drop(&got);
    CHECK(kr_fs_remove(lit("new")) == 0, "remove");
#endif
    const char* const all[] = {"a", "b", "c", "d", "empty", "link", "same", "pipe", "f"};
    for (size_t i = 0; i < sizeof(all) / sizeof(all[0]); i++) CHECK(kr_fs_remove(lit(all[i])) == 0, "remove");
    kr_str_drop(&large);
}

static void fs_links(void) {
    KrStr got;
    KrFsInfo info;
    CHECK(kr_fs_write(lit("file"), lit("12345")) == 0 && kr_fs_make_folder(lit("d")) == 0, "make");
    CHECK(kr_fs_symlink(lit("../file"), lit("d/link")) == 0, "make a link");
    CHECK(kr_fs_symlink(lit("other"), lit("d/link")) == EEXIST, "a link is in the way");
    check_file("d/link", lit("12345")); /* from the folder of the link */
    CHECK(kr_fs_read_link(lit("d/link"), &got) == 0 && is(got, "../file"), "read a link");
    kr_str_drop(&got);
    CHECK(kr_fs_info(lit("d/link"), true, &info) == 0, "info");
    CHECK(info.kind == KR_FS_FILE && info.size == 5 && info.is_symlink, "info through a link");
    CHECK(kr_fs_info(lit("d/link"), false, &info) == 0, "info");
    CHECK(info.kind == KR_FS_LINK && info.is_symlink, "info of a link");
    CHECK(kr_fs_info(lit("file"), true, &info) == 0 && !info.is_symlink, "info of a file");

    CHECK(kr_fs_chmod(lit("file"), 0640) == 0 && mode_of("file") == 0640, "chmod");
    CHECK(kr_fs_chmod(lit("d/link"), 0755) == 0 && mode_of("file") == 0755, "chmod through a link");
    CHECK(kr_fs_chmod(lit("d"), 01700) == 0 && mode_of("d") == 01700, "chmod of a folder");
    CHECK(kr_fs_chmod(lit("file"), 010000) == EINVAL && mode_of("file") == 0755, "no such permission");
    CHECK(kr_fs_chmod(lit("missing"), 0700) == ENOENT, "chmod of nothing");

    CHECK(kr_fs_read_link(lit("file"), &got) == EINVAL && got.ptr == NULL, "no link");
    CHECK(kr_fs_read_link(lit("missing"), &got) == ENOENT && got.ptr == NULL, "nothing there");
    /* Around the sizes that it tries, and to a place that does not exist. */
    const size_t sizes[] = {1, 255, 256, 257, 511, 512, 513, 1000};
    for (size_t i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++) {
        char target[1001];
        memset(target, 'x', sizeof(target));
        target[sizes[i]] = 0;
        for (size_t k = 100; k < sizes[i]; k += 100) target[k] = '/';
        CHECK(kr_fs_symlink(lit(target), lit("long")) == 0, "make a long link");
        CHECK(kr_fs_read_link(lit("long"), &got) == 0 && is(got, target), "read a long link");
        kr_str_drop(&got);
        CHECK(kr_fs_info(lit("long"), true, &info) == ENOENT && !info.is_symlink, "a broken link");
        CHECK(kr_fs_remove(lit("long")) == 0, "remove");
    }
    if (symlink("\xff", "long") == 0) { /* some systems do not allow it */
        CHECK(kr_fs_read_link(lit("long"), &got) == KR_ERR_NOT_TEXT && got.ptr == NULL, "not text");
        CHECK(kr_fs_remove(lit("long")) == 0, "remove");
    }
    CHECK(kr_fs_remove(lit("d/link")) == 0 && kr_fs_remove(lit("d")) == 0, "remove");
    CHECK(kr_fs_remove(lit("file")) == 0, "remove");
}

/* What `kr_fs_remove_all` does with the disk goes through these two. With `swap`, somebody
 * else changes the folders just before its call number `swap_at`. */
static void (*swap)(void);
static int swap_at;

static void before_call(void) {
    if (swap != NULL && swap_at-- == 0) swap();
}

static int test_openat(int in, const char* name, int flags) {
    before_call();
    return openat(in, name, flags);
}

static int test_unlinkat(int in, const char* name, int flags) {
    before_call();
    return unlinkat(in, name, flags);
}

/* Puts a link to other files where a folder was. */
static void swap_for_link(void) {
    if (rename("tree/a", "aside") == 0) CHECK(symlink("../keep", "tree/a") == 0, "symlink");
}

/* Moves a folder while it is being emptied. Now ".." is a folder with other files. */
static void swap_away(void) {
    if (rename("tree/a/b", "keep/b") != 0) CHECK(errno == ENOENT, "rename");
}

static void make_tree(const char* top) {
    char path[100];
    const char* const folders[] = {"", "/a", "/a/b", "/a/b/c", "/a/z", "/z"};
    for (size_t i = 0; i < sizeof(folders) / sizeof(folders[0]); i++) {
        snprintf(path, sizeof(path), "%s%s", top, folders[i]);
        CHECK(kr_fs_make_folder(lit(path)) == 0, "make");
        snprintf(path, sizeof(path), "%s%s/file", top, folders[i]);
        CHECK(kr_fs_write(lit(path), lit("text")) == 0, "write");
    }
}

static void remove_while_it_changes(void (*how)(void)) {
    bool before_the_end = true;
    for (int at = 0; before_the_end; at++) {
        CHECK(at < 1000, "it does not end");
        /* `keep` has the same names, so a mistake would find something to delete. */
        CHECK(kr_fs_make_folder(lit("keep")) == 0, "make");
        const char* const kept[] = {"keep/z", "keep/c", "keep/a", "keep/a/z"};
        for (size_t i = 0; i < 4; i++) CHECK(kr_fs_make_folder(lit(kept[i])) == 0, "make");
        CHECK(kr_fs_write(lit("keep/file"), lit("mine")) == 0, "write");
        CHECK(kr_fs_write(lit("keep/z/file"), lit("mine")) == 0, "write");
        make_tree("tree");
        swap = how;
        swap_at = at;
        int err = kr_fs_remove_all(lit("tree"));
        swap = NULL;
        before_the_end = swap_at < 0;
        CHECK(before_the_end || err == 0, "nobody changed anything");
        CHECK(err != 0 || access("tree", F_OK) != 0, "it says that everything is gone");
        check_file("keep/file", lit("mine"));
        check_file("keep/z/file", lit("mine"));
        for (size_t i = 0; i < 4; i++) CHECK(access(kept[i], F_OK) == 0, "it deleted the files of somebody else");
        const char* const rest[] = {"tree", "aside", "keep"};
        for (size_t i = 0; i < 3; i++) {
            err = kr_fs_remove_all(lit(rest[i]));
            CHECK((err == 0 || err == ENOENT) && access(rest[i], F_OK) != 0, "remove the rest");
        }
    }
}

/* Its full path is far longer than the system allows, and there are far more folders than
 * files that may be open. */
static void remove_deep(void) {
    char name[101];
    struct rlimit before;
    memset(name, 'n', 100);
    name[100] = 0;
    CHECK(kr_fs_make_folder(lit("deep")) == 0, "make");
    int fd = open("deep", O_RDONLY | O_DIRECTORY);
    for (int i = 0; i < 300; i++) {
        CHECK(mkdirat(fd, name, 0700) == 0, "make");
        CHECK(i % 10 != 0 || mkdirat(fd, "other", 0700) == 0, "make");
        int next = openat(fd, name, O_RDONLY | O_DIRECTORY);
        CHECK(next >= 0 && close(fd) == 0, "open");
        fd = next;
    }
    close(fd);
    CHECK(getrlimit(RLIMIT_NOFILE, &before) == 0, "getrlimit");
    struct rlimit few = before;
    few.rlim_cur = 30;
    CHECK(setrlimit(RLIMIT_NOFILE, &few) == 0, "setrlimit");
    CHECK(kr_fs_remove_all(lit("deep")) == 0 && access("deep", F_OK) != 0, "a deep folder");
    CHECK(setrlimit(RLIMIT_NOFILE, &before) == 0, "setrlimit");
}

static void fs_remove_all(void) {
    /* Never ask `kr_fs_remove_all` itself about "/". If it had a mistake, it would delete
     * everything on this computer. */
    const char* const bad[] = {"", "/", "//", ".", "..", "./", "../", "/.", "/..", "a/.", "a/..", "a/..//"};
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        KrStrView path = lit(bad[i]);
        CHECK(kr_fs_may_remove_all(&path) == (i == 0 ? ENOENT : EINVAL), "it would delete too much");
    }
    const char* const good[][2] = {{"a", "a"}, {"/a//", "/a"}, {"../a", "../a"}, {"...", "..."}, {"a/.b/", "a/.b"}};
    for (size_t i = 0; i < sizeof(good) / sizeof(good[0]); i++) {
        KrStrView path = lit(good[i][0]);
        CHECK(kr_fs_may_remove_all(&path) == 0 && kr_strview_eq(path, lit(good[i][1])), "a normal path");
    }
    KrStrView zero = {(const uint8_t*)"a\0/..", 5};
    CHECK(kr_fs_may_remove_all(&zero) == KR_ERR_ZERO_BYTE, "a zero byte in a name");

    make_tree("keep");
    make_tree("tree");
    CHECK(symlink("../keep", "tree/link") == 0 && symlink("../../keep/file", "tree/a/link") == 0, "links");
    CHECK(symlink("nowhere", "tree/broken") == 0 && symlink("..", "tree/a/up") == 0, "links");
    CHECK(mkfifo("tree/pipe", 0600) == 0 && chmod("tree/a/file", 0) == 0, "make");
    CHECK(kr_fs_write(lit("tree/a/ \n*?"), lit("")) == 0 && kr_fs_make_folder(lit("tree/-r \"'")) == 0, "names");
#if defined(__linux__) /* macOS only has names that are UTF-8 */
    CHECK(mkdir("tree/\xff", 0700) == 0 && mkdir("tree/\xff/\xfe", 0700) == 0, "a name that is not text");
#endif
    CHECK(kr_fs_make_folder(lit("tree/many")) == 0, "make");
    /* Long names, so the system does not give all of them at once. */
    for (int i = 0; i < 300; i++) {
        char name[240];
        snprintf(name, sizeof(name), "tree/many/%0220d", i);
        CHECK((i % 4 == 0 ? kr_fs_make_folder(lit(name)) : kr_fs_write(lit(name), lit(""))) == 0, "make many");
    }
    CHECK(symlink("tree", "to_tree") == 0, "symlink");
    CHECK(kr_fs_remove_all(lit("to_tree/")) == 0 && access("tree/many", F_OK) == 0, "only the link");
    CHECK(access("to_tree", F_OK) != 0, "the link is still there");
    CHECK(kr_fs_remove_all(lit("tree/")) == 0 && access("tree", F_OK) != 0, "remove everything");
    CHECK(kr_fs_remove_all(lit("tree")) == ENOENT, "it is gone");
    CHECK(kr_fs_remove_all(lit("keep/a/file")) == 0 && access("keep/a/file", F_OK) != 0, "one file");
    CHECK(access("keep/a/b/c/file", F_OK) == 0 && access("keep/z/file", F_OK) == 0, "it followed a link");
    CHECK(kr_fs_remove_all(lit("keep")) == 0, "remove everything");

    if (geteuid() != 0) {
        make_tree("tree");
        CHECK(chmod("tree/a/b", 0) == 0, "chmod");
        CHECK(kr_err_kind(kr_fs_remove_all(lit("tree"))) == KR_KIND_DENIED, "not allowed");
        CHECK(chmod("tree/a/b", 0700) == 0 && access("tree/a/b/file", F_OK) == 0, "chmod");
        /* Empty, so nobody has to look into it. */
        CHECK(kr_fs_make_folder(lit("tree/empty")) == 0 && chmod("tree/empty", 0) == 0, "chmod");
        /* Or nobody may go into it. */
        CHECK(kr_fs_make_folder(lit("tree/seen")) == 0 && chmod("tree/seen", 0400) == 0, "chmod");
        CHECK(kr_fs_make_folder(lit("tree/a/seen")) == 0 && chmod("tree/a/seen", 0600) == 0, "chmod");
        CHECK(kr_fs_remove_all(lit("tree")) == 0 && access("tree", F_OK) != 0, "remove everything");
        CHECK(kr_fs_make_folder(lit("empty")) == 0 && chmod("empty", 0) == 0, "chmod");
        CHECK(kr_fs_remove_all(lit("empty")) == 0 && access("empty", F_OK) != 0, "remove everything");
    }
    remove_deep();
    remove_while_it_changes(swap_for_link);
    remove_while_it_changes(swap_away);
}

/* The folder for temporary folders comes from outside, so it can be anything. */
static void temp_folders(void) {
    const char* own = getenv("TMPDIR");
    KrStr before = {NULL, 0, 0};
    if (own != NULL) kr_text_add(&before, kr_strview_lit(own, strlen(own) + 1u));
    KrStr made;
    CHECK(kr_fs_make_folder(lit("temp")) == 0, "make");
    setenv("TMPDIR", "temp///", 1);
    CHECK(kr_fs_make_temp_folder(&made) == 0, "temp folder");
    CHECK(kr_text_starts_with(view(&made), lit("temp/kraken-")), "slashes at the end");
    CHECK(kr_fs_remove(view(&made)) == 0, "remove");
    kr_str_drop(&made);
    setenv("TMPDIR", "/", 1);
    if (kr_fs_make_temp_folder(&made) == 0) { /* only for root */
        CHECK(kr_text_starts_with(view(&made), lit("/kraken-")), "in the first folder");
        CHECK(kr_fs_remove(view(&made)) == 0, "remove");
        kr_str_drop(&made);
    }
    /* macOS does not allow such a name. */
    if (mkdir("temp/\xff", 0700) == 0) {
        setenv("TMPDIR", "temp/\xff", 1);
        CHECK(kr_fs_make_temp_folder(&made) == KR_ERR_NOT_TEXT && made.ptr == NULL, "a bad name");
        CHECK(rmdir("temp/\xff") == 0, "it left a folder behind");
    }
    CHECK(kr_fs_remove(lit("temp")) == 0, "remove");
    if (own != NULL) setenv("TMPDIR", (const char*)before.ptr, 1);
    else unsetenv("TMPDIR");
    kr_str_drop(&before);
}

static void errors(void) {
    static const int numbers[] = {ENOENT, EACCES, 99999, KR_ERR_ZERO_BYTE, KR_ERR_NOT_TEXT,
                                  KR_ERR_TOO_LARGE, KR_ERR_STOPPED, KR_ERR_NO_ADDRESS,
                                  KR_ERR_SAME_FILE, KR_ERR_ONLY_READS, KR_ERR_ONLY_WRITES};
    KrStr text = kr_err_text(ENOENT);
    CHECK(is(text, "No such file or directory"), "text of an error");
    kr_str_drop(&text);
    for (size_t i = 0; i < sizeof(numbers) / sizeof(numbers[0]); i++) {
        text = kr_err_text(numbers[i]);
        CHECK(text.len > 5, "text of an error");
        kr_str_drop(&text);
    }
}

static void fs(void) {
    int before = open_files();
    fs_files();
    fs_pieces();
    fs_open_files();
    fs_whole();
    fs_folders();
    fs_names();
    fs_copies();
    fs_links();
    fs_remove_all();
    temp_folders();
    errors();
    CHECK(open_files() == before, "a file was left open");
}

/* ---- clock ---- */

static void same_date(int64_t ms) {
    time_t s = (time_t)(ms >= 0 ? ms / 1000 : -((-(ms + 1)) / 1000) - 1);
    struct tm t;
    KrDate d = kr_time_to_date(ms);
    CHECK(gmtime_r(&s, &t) != NULL, "gmtime_r");
    CHECK(d.year == (int64_t)t.tm_year + 1900 && d.month == t.tm_mon + 1 && d.day == t.tm_mday, "date");
    CHECK(d.hour == t.tm_hour && d.minute == t.tm_min && d.second == t.tm_sec, "time of day");
    CHECK(d.weekday == t.tm_wday && d.ms == (int)(ms - (int64_t)s * 1000), "weekday and ms");
    int64_t back = 0;
    bool near = d.year >= -200000000 && d.year <= 200000000;
    CHECK(kr_time_from_date(&d, &back) == near && (!near || back == ms), "back from a date");
    if (d.year >= 0 && d.year <= 9999) {
        char wanted[64];
        KrStr text = kr_time_http_text(ms);
        strftime(wanted, sizeof(wanted), "%a, %d %b ", &t);
        CHECK(kr_text_starts_with(view(&text), lit(wanted)), "HTTP date");
        kr_str_drop(&text);
    }
}

static void clocks(void) {
    static const int64_t edges[] = {0, 951782400000, 1709164800000, -62135596800000, -2208988800000,
                                    INT64_MAX - 1000, INT64_MIN + 1000, 4102444800000};
    uint64_t x = (uint64_t)kr_time_now_ms();
    for (size_t i = 0; i < 8; i++) {
        for (int64_t near = -1000; near <= 1000; near += 250) same_date(edges[i] + near);
    }
    for (int i = 0; i < 100000; i++) {
        x = x * 6364136223846793005u + 1442695040888963407u;
        same_date((int64_t)x >> (x >> 7) % 40u);
    }
    CHECK(kr_time_limit(-1) == KR_TIME_NEVER && kr_time_limit(INT64_MAX) == KR_TIME_NEVER, "no limit");
    CHECK(kr_time_limit(INT64_MAX / 1000000) == KR_TIME_NEVER, "a limit in 292 years");
    CHECK(kr_time_left(KR_TIME_NEVER) == KR_TIME_NEVER, "no limit");
    CHECK(kr_time_left(kr_time_limit(0)) == 0, "a limit of 0");
    const int64_t left = kr_time_left(kr_time_limit(60000));
    CHECK(left > 0 && left <= 60000000000, "a limit of a minute");

    /* Every day from 1696 to 2243. */
    for (int64_t day = -100000; day < 100000; day++) same_date(day * 86400000);

    static const KrDate wrong[] = {
        {2026, 2, 29, 0, 0, 0, 0, 0},   {1900, 2, 29, 0, 0, 0, 0, 0}, {2026, 4, 31, 0, 0, 0, 0, 0},
        {2026, 13, 1, 0, 0, 0, 0, 0},   {2026, 0, 1, 0, 0, 0, 0, 0},  {2026, 1, 0, 0, 0, 0, 0, 0},
        {2026, 1, 1, 24, 0, 0, 0, 0},   {2026, 1, 1, 0, 60, 0, 0, 0}, {2026, 1, 1, 0, 0, 60, 0, 0},
        {2026, 1, 1, 0, 0, 0, 1000, 0}, {2026, 1, 1, -1, 0, 0, 0, 0}, {INT64_MAX, 1, 1, 0, 0, 0, 0, 0},
        {INT64_MIN, 1, 1, 0, 0, 0, 0, 0}, {2026, INT_MIN, 1, 0, 0, 0, 0, 0},
    };
    int64_t ms = 0;
    for (size_t i = 0; i < sizeof(wrong) / sizeof(wrong[0]); i++) {
        CHECK(!kr_time_from_date(&wrong[i], &ms), "a date that does not exist");
    }
    KrDate leap = {2000, 2, 29, 23, 59, 59, 999, 0};
    CHECK(kr_time_from_date(&leap, &ms) && ms == 951868799999, "29 February 2000");
    static const struct { int64_t ms; const char* iso; const char* http; } known[] = {
        {1798142580123, "2026-12-24T20:03:00.123Z", "Thu, 24 Dec 2026 20:03:00 GMT"},
        {784111777000, "1994-11-06T08:49:37.000Z", "Sun, 06 Nov 1994 08:49:37 GMT"},
        {-1, "1969-12-31T23:59:59.999Z", "Wed, 31 Dec 1969 23:59:59 GMT"},
    };
    for (size_t i = 0; i < 3; i++) {
        KrStr iso = kr_time_iso_text(known[i].ms);
        KrStr http = kr_time_http_text(known[i].ms);
        CHECK(is(iso, known[i].iso) && is(http, known[i].http), "a date as text");
        kr_str_drop(&iso);
        kr_str_drop(&http);
    }
    int64_t from = kr_time_timer_ns();
    kr_time_sleep_ms(60);
    kr_time_sleep_ms(0);
    kr_time_sleep_ms(-5);
    CHECK(kr_time_timer_ns() - from >= 60000000, "it did not wait long enough");
#if defined(__APPLE__)
    /* Every wait of the system uses this clock. Another one is a little faster or slower, so waits seem to end too
     * early. */
    for (int i = 0; i < 1000; i++) {
        int64_t before = (int64_t)clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        int64_t now = kr_time_timer_ns();
        int64_t after = (int64_t)clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
        CHECK(before <= now && now <= after, "it is the clock of the system");
    }
#endif
    CHECK(kr_time_now_ms() / 1000 - (int64_t)time(NULL) <= 1, "the clock");
}

/* ---- the programs that the exec tests run ---- */

static void put(const char* s) {
    CHECK(kr_sys_write_all(1, lit(s)) == 0, "write");
}

static void put_number(long n) {
    char buf[32];
    snprintf(buf, sizeof(buf), "%ld\n", n);
    put(buf);
}

static int child(const char* what, int argc, char** argv) {
    static char part[65536];
    memset(part, 'x', sizeof(part));
    if (strcmp(what, "args") == 0) {
        for (int i = 0; i < argc; i++) {
            put("[");
            put(argv[i]);
            put("]");
        }
    } else if (strcmp(what, "env") == 0) {
        for (char** e = environ; *e != NULL; e++) {
            put(*e);
            put("\n");
        }
    } else if (strcmp(what, "dir") == 0) {
        put(getcwd(part, sizeof(part)));
    } else if (strcmp(what, "exit") == 0) {
        return atoi(argv[0]);
    } else if (strcmp(what, "signal") == 0) {
        raise(atoi(argv[0]));
    } else if (strcmp(what, "cat") == 0) { /* to both streams */
        ssize_t n;
        while ((n = kr_sys_read(0, part, sizeof(part))) > 0) {
            CHECK(kr_sys_write_all(1, (KrStrView){(uint8_t*)part, (size_t)n}) == 0, "write");
            CHECK(kr_sys_write_all(2, (KrStrView){(uint8_t*)part, (size_t)n}) == 0, "write");
        }
    } else if (strcmp(what, "no-input") == 0) {
        close(0);
        put("fine");
        kr_time_sleep_ms(50);
    } else if (strcmp(what, "write") == 0) {
        size_t left = (size_t)atol(argv[0]);
        while (left > 0) {
            size_t n = left < sizeof(part) ? left : sizeof(part);
            CHECK(kr_sys_write_all(1, (KrStrView){(uint8_t*)part, n}) == 0, "write");
            left -= n;
        }
    } else if (strcmp(what, "flood") == 0) {
        for (;;) kr_sys_write_all(argc > 0 ? 2 : 1, (KrStrView){(uint8_t*)part, sizeof(part)});
    } else if (strcmp(what, "sleep") == 0) {
        signal(SIGTERM, SIG_IGN);
        put("asleep");
        kr_time_sleep_ms(100000);
    } else if (strcmp(what, "quiet") == 0) { /* goes on after closing its output */
        close(1);
        close(2);
        kr_time_sleep_ms(80);
        return 5;
    } else if (strcmp(what, "leave") == 0 || strcmp(what, "leave-and-sleep") == 0) {
        pid_t pid = fork();
        if (pid == 0) {
            kr_time_sleep_ms(EXEC_LONG_MS);
            _exit(0);
        }
        put_number(pid);
        if (strcmp(what, "leave-and-sleep") == 0) kr_time_sleep_ms(EXEC_LONG_MS);
        return 3;
    } else if (strcmp(what, "escape") == 0) { /* goes on in another session */
        int ready[2];
        CHECK(pipe(ready) == 0, "pipe");
        pid_t pid = fork();
        if (pid == 0) {
            setsid();
            close(ready[0]);
            close(ready[1]);
            signal(SIGPIPE, SIG_IGN);
            int64_t end = kr_time_timer_ns() + INT64_C(1000000) * EXEC_LONG_MS;
            if (argc > 0) kr_time_sleep_ms(EXEC_LONG_MS); /* silent, but the pipes stay open */
            while (kr_time_timer_ns() < end && kr_sys_write(1, part, sizeof(part)) > 0) {}
            _exit(0);
        }
        close(ready[1]);
        CHECK(kr_sys_read(ready[0], part, 1) == 0, "wait");
        fprintf(stderr, "%d", (int)pid);
        return 4;
    } else if (strcmp(what, "files") == 0) {
        for (int fd = 0; fd < 1024; fd++) {
            if (fcntl(fd, F_GETFD) != -1) put_number(fd);
        }
    } else if (strcmp(what, "limit") == 0) {
        struct rlimit r;
        CHECK(getrlimit(RLIMIT_NOFILE, &r) == 0, "getrlimit");
        printf("%llu %llu", (unsigned long long)r.rlim_cur, (unsigned long long)r.rlim_max);
    } else if (strcmp(what, "signals") == 0) {
        sigset_t blocked;
        sigprocmask(SIG_BLOCK, NULL, &blocked);
        for (int s = 1; s < 32; s++) {
            struct sigaction act;
            if (s == SIGKILL || s == SIGSTOP || sigaction(s, NULL, &act) != 0) continue;
            if (sigismember(&blocked, s)) put("blocked ");
            if (act.sa_handler == SIG_IGN) put("ignored ");
        }
    } else {
        return 99;
    }
    return 0;
}

/* ---- exec ---- */

static const char* self;

/* An x86-64 emulator reports that a missing program started, and keeps files of
 * its own open in every program. */
static bool emulated(void) {
    char* none[] = {NULL};
    pid_t pid;
    if (posix_spawn(&pid, "/nowhere/program", NULL, NULL, none, none) != 0) return false;
    waitpid(pid, NULL, 0);
    return true;
}

static bool only_normal_files(KrStr list) {
    if (!emulated()) return is(list, "0\n1\n2\n");
    return kr_text_starts_with(view(&list), lit("0\n1\n2\n")) && !kr_text_contains(view(&list), lit("\n77\n"));
}

/* Runs `os_test child what [arg]`. */
static KrExecDone run(const char* what, const char* arg, KrStrView input, int64_t timeout_ms, size_t max) {
    KrStrView args[] = {lit(self), lit("child"), lit(what), lit(arg == NULL ? "" : arg)};
    KrExec job = {.args = args, .arg_count = arg == NULL ? 3 : 4, .input = input, .keep_env = true,
                  .timeout_ms = timeout_ms, .max_output = max};
    KrExecDone done;
    int err = kr_exec(&job, &done);
    if (err != 0) {
        fprintf(stderr, "FAILED: could not start '%s': %s\n", what, strerror(err));
        exit(1);
    }
    return done;
}

static bool ended_with(const KrExecDone* d, int code, int sig) {
    if (d->code == code && d->signal == sig) return true;
    fprintf(stderr, "code %d, signal %d, timed out %d, too much %d, errors: %.*s\n", d->code, d->signal,
            d->timed_out, d->too_much_output, (int)(d->err.len < 500 ? d->err.len : 500),
            d->err.len == 0 ? "" : (const char*)d->err.ptr);
    return false;
}

/* A process that nobody waits for can stay as a zombie for a moment. */
static void check_gone(KrStr number) {
    KrStr name;
    CHECK(number.len > 0 && kr_sys_name(view(&number), &name) == 0, "number of a process");
    pid_t pid = (pid_t)atoi((const char*)name.ptr);
    kr_str_drop(&name);
    CHECK(pid > 1, "number of a process");
    for (int i = 0; i < 500; i++) {
        if (kill(pid, 0) != 0 && errno == ESRCH) return;
        kr_time_sleep_ms(10);
    }
    CHECK(false, "a program it started is still running");
}

/* For programs that end by themselves. It only has to catch one that hangs: on a busy
 * computer, starting a program with ThreadSanitizer has taken more than a minute. */
#define EXEC_LIMIT_MS 200000

static void exec_basics(void) {
    KrExecDone d;
    /* Everything here would mean something to a shell. */
    KrStrView args[] = {lit(self), lit("child"), lit("args"), lit("$(id) `id` $HOME"), lit("a  b"), lit(""),
                        lit("; rm x && y | z > w"), lit("'\"\\"), lit("*"), lit("\n"), lit("caf\xc3\xa9")};
    KrExec job = {.args = args, .arg_count = 11, .timeout_ms = -1, .max_output = SIZE_MAX, .keep_env = true};
    CHECK(kr_exec(&job, &d) == 0 && ended_with(&d, 0, 0), "args");
    CHECK(is(d.out, "[$(id) `id` $HOME][a  b][][; rm x && y | z > w]['\"\\][*][\n][caf\xc3\xa9]"), "args");
    CHECK(d.err.len == 0 && !d.timed_out && !d.too_much_output, "args");
    kr_exec_done_drop(&d);

    d = run("exit", "42", lit(""), EXEC_LIMIT_MS, 100);
    CHECK(ended_with(&d, 42, 0), "exit code");
    d = run("signal", "15", lit(""), EXEC_LIMIT_MS, 100);
    CHECK(ended_with(&d, -1, 15), "signal");

    CHECK(kr_fs_make_folder(lit("folder")) == 0, "make");
    args[2] = lit("dir");
    job.arg_count = 3;
    job.dir = lit("folder");
    CHECK(kr_exec(&job, &d) == 0 && ended_with(&d, 0, 0), "dir");
    CHECK(kr_text_ends_with(view(&d.out), lit("/folder")), "dir");
    kr_exec_done_drop(&d);
    CHECK(kr_fs_remove(lit("folder")) == 0, "remove");
    CHECK(kr_exec(&job, &d) == ENOENT && d.out.ptr == NULL, "a folder that is gone");
    job.dir = lit("/dev/null");
    CHECK(kr_exec(&job, &d) == ENOTDIR, "a folder that is a file");
    job.dir = kr_strview_lit("/\0x", 3);
    CHECK(kr_exec(&job, &d) == KR_ERR_ZERO_BYTE, "zero byte in the folder");
    job.dir = lit("");

    /* The environment: none, only ours, and ours in place of the old value. */
    args[2] = lit("env");
    job.keep_env = false;
    KrStrView env[] = {lit("KR_ONE=1"), lit("KR_TWO=a=b")};
    job.env = env;
    job.env_count = 2;
    CHECK(kr_exec(&job, &d) == 0 && ended_with(&d, 0, 0), "env");
    CHECK(kr_text_starts_with(view(&d.out), lit("KR_ONE=1\nKR_TWO=a=b\n")), "only the given environment");
    CHECK(!kr_text_contains(view(&d.out), lit("PATH=")), "only the given environment");
    kr_exec_done_drop(&d);
    CHECK(setenv("KR_ONE", "old", 1) == 0 && setenv("KR_ONE_MORE", "kept", 1) == 0, "setenv");
    job.keep_env = true;
    CHECK(kr_exec(&job, &d) == 0 && ended_with(&d, 0, 0), "env");
    CHECK(kr_text_contains(view(&d.out), lit("KR_ONE=1\n")), "a new value");
    CHECK(!kr_text_contains(view(&d.out), lit("KR_ONE=old")), "the old value is there too");
    CHECK(kr_text_contains(view(&d.out), lit("KR_ONE_MORE=kept\n")), "a kept value");
    kr_exec_done_drop(&d);
    env[0] = lit("no value");
    CHECK(kr_exec(&job, &d) == EINVAL, "environment without =");
    env[0] = kr_strview_lit("A=1\0B=2", 7);
    CHECK(kr_exec(&job, &d) == KR_ERR_ZERO_BYTE, "zero byte in the environment");
    job.env_count = 0;
    args[1] = kr_strview_lit("child\0x", 7);
    CHECK(kr_exec(&job, &d) == KR_ERR_ZERO_BYTE, "zero byte in an argument");
    job.arg_count = 0;
    CHECK(kr_exec(&job, &d) == EINVAL, "no program");
}

static void write_script(const char* path, const char* text, mode_t mode) {
    CHECK(kr_fs_write(lit(path), lit(text)) == 0 && chmod(path, mode) == 0, "write a script");
}

static int try_name(const char* name, KrExecDone* d) {
    KrStrView args[] = {lit(name)};
    KrExec job = {.args = args, .arg_count = 1, .timeout_ms = EXEC_LIMIT_MS, .max_output = 1000, .keep_env = true};
    int err = kr_exec(&job, d);
    kr_str_drop(&d->out);
    kr_str_drop(&d->err);
    return err;
}

static void exec_names(void) {
    KrExecDone d;
    KrStr here;
    CHECK(kr_fs_real_path(lit("."), &here) == 0, "here");
    CHECK(kr_fs_make_folder(lit("bin")) == 0, "make");
    write_script("bin/kr-good", "#!/bin/sh\nexit 6\n", 0755);
    write_script("bin/kr-plain", "exit 0\n", 0755);
    write_script("bin/kr-locked", "#!/bin/sh\nexit 0\n", 0644);
    write_script("kr-here", "#!/bin/sh\nexit 0\n", 0755);
    KrStr old = kr_str_from_view(lit(getenv("PATH") == NULL ? "" : getenv("PATH")));
    KrStr path = {NULL, 0, 0};
    kr_text_add(&path, lit(":.:bin:/nowhere:"));
    kr_text_add(&path, view(&here));
    kr_text_add(&path, kr_strview_lit("/bin:/usr/bin:/bin\0", 19));
    CHECK(setenv("PATH", (const char*)path.ptr, 1) == 0, "setenv");

    CHECK(try_name("kr-good", &d) == 0 && d.code == 6, "a program in PATH");
    CHECK(try_name("./bin/kr-good", &d) == 0 && d.code == 6, "a program by its path");
    CHECK(try_name("true", &d) == 0 && d.code == 0, "a program of the system");
    CHECK(try_name("kr-missing", &d) == ENOENT, "a missing program");
    CHECK(try_name("./kr-missing", &d) == ENOENT, "a missing program");
    CHECK(try_name("", &d) == ENOENT, "no name");
    CHECK(try_name("kr-locked", &d) == EACCES, "a file that may not run");
    if (!emulated()) {
        CHECK(try_name("kr-plain", &d) == ENOEXEC, "a shell ran a file that is not a program");
        CHECK(try_name("./bin/kr-plain", &d) == ENOEXEC, "a shell ran a file that is not a program");
    }
    KrStrView arg = lit("./kr-good");
    KrExec job = {.args = &arg, .arg_count = 1, .dir = lit("bin"), .timeout_ms = EXEC_LIMIT_MS, .max_output = 9};
    CHECK(kr_exec(&job, &d) == 0 && d.code == 6, "a path that starts in the given folder");
    CHECK(try_name("bin", &d) == ENOENT && try_name("./bin", &d) == EACCES, "a folder is not a program");
    CHECK(mkfifo("queue", 0755) == 0, "make a pipe with a name");
    CHECK(try_name("./queue", &d) == EACCES, "a pipe is not a program");
    CHECK(kr_fs_remove(lit("queue")) == 0, "remove");
    CHECK(try_name("kr-here", &d) == ENOENT, "it ran a program from the current folder");
    CHECK(unsetenv("PATH") == 0 && try_name("true", &d) == 0 && d.code == 0, "no PATH");

    kr_text_add(&old, kr_strview_lit("\0", 1));
    CHECK(setenv("PATH", (const char*)old.ptr, 1) == 0, "setenv");
    const char* const files[] = {"bin/kr-good", "bin/kr-plain", "bin/kr-locked", "bin", "kr-here"};
    for (size_t i = 0; i < 5; i++) CHECK(kr_fs_remove(lit(files[i])) == 0, "remove");
    kr_str_drop(&here);
    kr_str_drop(&old);
    kr_str_drop(&path);
}

static void exec_streams(void) {
    /* More than fits in a pipe, in all three directions at once. In steps of a few bytes,
     * 3 MB can take more than half a minute. */
    size_t size = KR_SYS_MOST < 1000 ? 300000 : 3000000;
    KrStr large = {NULL, 0, 0};
    for (uint32_t i = 0; large.len < size; i++) {
        uint8_t b[4] = {(uint8_t)i, (uint8_t)(i >> 8), (uint8_t)(i >> 16), 0xff};
        kr_text_add(&large, (KrStrView){b, 4});
    }
    KrExecDone d = run("cat", NULL, view(&large), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && kr_str_eq(d.out, large) && kr_str_eq(d.err, large), "cat");
    kr_exec_done_drop(&d);
    d = run("cat", NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && d.out.len == 0, "cat nothing");
    /* It closes its input, so writing fails and sends this program SIGPIPE. */
    d = run("no-input", NULL, view(&large), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && is(d.out, "fine"), "a program that does not read");
    kr_exec_done_drop(&d);
    sigset_t waiting;
    sigpending(&waiting);
    CHECK(!sigismember(&waiting, SIGPIPE), "SIGPIPE is left over");
    sigset_t blocked;
    pthread_sigmask(SIG_BLOCK, NULL, &blocked);
    CHECK(!sigismember(&blocked, SIGPIPE), "SIGPIPE is still blocked");
    d = run("exit", "9", view(&large), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 9, 0), "a program that ends without reading");
    kr_str_drop(&large);

    d = run("write", "100000", lit(""), EXEC_LIMIT_MS, 100000);
    CHECK(ended_with(&d, 0, 0) && d.out.len == 100000 && !d.too_much_output, "exactly the most");
    kr_exec_done_drop(&d);
    d = run("write", "100001", lit(""), EXEC_LIMIT_MS, 100000);
    CHECK(d.out.len == 100000 && d.too_much_output && !d.timed_out, "one byte too much");
    kr_exec_done_drop(&d);
    d = run("write", "1", lit(""), EXEC_LIMIT_MS, 0);
    CHECK(d.out.ptr == NULL && d.too_much_output, "no output allowed");
    d = run("flood", NULL, lit(""), EXEC_LIMIT_MS, 1000000);
    CHECK(ended_with(&d, -1, SIGKILL) && d.out.len == 1000000 && d.too_much_output, "endless output");
    kr_exec_done_drop(&d);
    d = run("flood", "errors", lit(""), EXEC_LIMIT_MS, 1000000);
    CHECK(ended_with(&d, -1, SIGKILL) && d.err.len == 1000000 && d.too_much_output, "endless errors");
    kr_exec_done_drop(&d);
}

static void exec_endings(void) {
    KrExecDone d;
    int64_t from;
    /* On a busy computer, one of them can take long. */
    for (int again = 0;; again++) {
        from = kr_time_timer_ns();
        d = run("sleep", NULL, lit(""), 300, SIZE_MAX);
        int64_t took = (kr_time_timer_ns() - from) / 1000000;
        CHECK(ended_with(&d, -1, SIGKILL) && d.timed_out && took >= 300, "a program that never ends");
        kr_exec_done_drop(&d);
        if (took < 10000) break;
        CHECK(again < 5, "stopping took too long");
    }
    d = run("sleep", NULL, lit(""), 0, SIZE_MAX);
    CHECK(ended_with(&d, -1, SIGKILL) && d.timed_out, "no time at all");
    kr_exec_done_drop(&d);
    d = run("quiet", NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 5, 0), "a program that closes its output");

    /* What it started has the pipes open, but must not make us wait. */
    from = kr_time_timer_ns();
    d = run("leave", NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 3, 0) && !d.timed_out, "a program that leaves another one running");
    CHECK((kr_time_timer_ns() - from) / 1000000 < EXEC_NOT_LONG_MS, "it waited for the other one");
    check_gone(d.out);
    kr_exec_done_drop(&d);
    /* On a busy computer it may not get as far as writing the number, so then it gets
     * more time. */
    for (int64_t limit = 1000;; limit *= 4) {
        from = kr_time_timer_ns();
        d = run("leave-and-sleep", NULL, lit(""), limit, SIZE_MAX);
        CHECK(ended_with(&d, -1, SIGKILL) && d.timed_out, "two programs that never end");
        CHECK((kr_time_timer_ns() - from) / 1000000 < EXEC_NOT_LONG_MS, "it waited for the other one");
        if (d.out.len > 0 || limit > 60000) break;
        kr_exec_done_drop(&d);
    }
    check_gone(d.out);
    kr_exec_done_drop(&d);
    /* These get away. One keeps writing and one is silent. We cannot stop them, but
     * must not wait for them. */
    for (int silent = 0; silent < 2; silent++) {
        from = kr_time_timer_ns();
        d = run("escape", silent ? "silent" : NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
        CHECK(ended_with(&d, 4, 0) && !d.timed_out, "a program that leaves its group");
        KrStr name;
        CHECK(kr_sys_name(view(&d.err), &name) == 0, "its number");
        kill((pid_t)atoi((const char*)name.ptr), SIGKILL);
        kr_str_drop(&name);
        kr_exec_done_drop(&d);
        CHECK((kr_time_timer_ns() - from) / 1000000 < EXEC_NOT_LONG_MS, "it waited for a program that got away");
    }
}

static void exec_clean(void) {
    /* Files and signal settings of this program that the new one must not get. */
    int extra = open("/dev/null", O_RDONLY);
    CHECK(extra > 2 && dup2(extra, 77) == 77, "open");
    KrExecDone d = run("files", NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && only_normal_files(d.out), "open files");
    kr_exec_done_drop(&d);
    close(extra);
    close(77);
    sigset_t some;
    sigset_t before;
    sigemptyset(&some);
    sigaddset(&some, SIGTERM);
    sigaddset(&some, SIGPIPE);
    pthread_sigmask(SIG_BLOCK, &some, &before);
    signal(SIGINT, SIG_IGN);
    signal(SIGPIPE, SIG_IGN);
    signal(SIGCHLD, SIG_IGN);
    d = run("signals", NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && d.out.len == 0, "signal settings");
    d = run("exit", "7", lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 7, 0), "exit code when SIGCHLD was ignored");
    signal(SIGINT, SIG_DFL);
    signal(SIGPIPE, SIG_DFL);
    pthread_sigmask(SIG_SETMASK, &before, NULL);
    /* Now the signal would end this program, if `kr_exec` did not look at the setting each time. */
    KrStrView much = {calloc(1, 1u << 20), 1u << 20};
    CHECK(much.ptr != NULL, "memory");
    d = run("no-input", NULL, much, EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && is(d.out, "fine"), "SIGPIPE was set back to normal");
    kr_exec_done_drop(&d);
    free((void*)(uintptr_t)much.ptr);
}

static void exec_all(void) {
    int before = open_files();
    exec_basics();
    exec_names();
    exec_streams();
    exec_endings();
    exec_clean();
    CHECK(open_files() == before, "a file was left open");
    /* After `posix_spawn` has failed, macOS still counts a child that nobody can wait for.
     * It goes away by itself, usually within a few milliseconds. `emulated` does that. */
    pid_t left;
    int64_t start = kr_time_timer_ns();
    while ((left = waitpid(-1, NULL, WNOHANG)) == 0) {
        CHECK(kr_time_timer_ns() - start < 20 * (int64_t)1000000000, "a child is still running");
        kr_time_sleep_ms(1);
    }
    CHECK(left == -1 && errno == ECHILD, "a zombie was left");
}

static void closed(void) {
    int errors = fcntl(2, F_DUPFD_CLOEXEC, 100);
    close(0);
    close(1);
    close(2);
    KrExecDone d = run("cat", NULL, lit("text"), EXEC_LIMIT_MS, SIZE_MAX);
    bool ok = d.code == 0 && is(d.out, "text") && is(d.err, "text");
    kr_exec_done_drop(&d);
    CHECK(dup2(errors, 2) == 2 && ok, "files 0, 1 and 2 were closed");
}

/* ---- interrupts ---- */

static volatile sig_atomic_t alarms;

static void on_alarm(int sig) {
    (void)sig;
    alarms++;
}

static void interrupts(void) {
    struct sigaction act;
    memset(&act, 0, sizeof(act));
    act.sa_handler = on_alarm; /* without SA_RESTART, so calls return EINTR */
    CHECK(sigaction(SIGALRM, &act, NULL) == 0, "sigaction");
    struct itimerval often = {{0, 1000}, {0, 1000}};
    CHECK(setitimer(ITIMER_REAL, &often, NULL) == 0, "setitimer");
    fs();
    int64_t from = kr_time_timer_ns();
    kr_time_sleep_ms(100);
    CHECK(kr_time_timer_ns() - from >= 100000000, "it did not wait long enough");
    exec_basics();
    exec_streams();
    exec_endings();
    CHECK(alarms > 50, "too few signals to test anything");
    struct itimerval never = {{0, 0}, {0, 0}};
    setitimer(ITIMER_REAL, &never, NULL);
}

/* ---- threads ---- */

static void* use_exec(void* arg) {
    size_t me = (size_t)(uintptr_t)arg;
    for (size_t i = 0; i < 12; i++) {
        KrExecDone d;
        char text[64];
        snprintf(text, sizeof(text), "thread %zu, turn %zu", me, i);
        switch ((me + i) % 4u) {
        case 0:
            d = run("cat", NULL, lit(text), EXEC_LIMIT_MS, 1000);
            CHECK(ended_with(&d, 0, 0) && is(d.out, text) && is(d.err, text), "cat");
            break;
        case 1:
            snprintf(text, sizeof(text), "%zu", me * 12u + i);
            d = run("exit", text, lit(text), EXEC_LIMIT_MS, 1000);
            CHECK(ended_with(&d, (int)(me * 12u + i), 0), "exit code");
            break;
        case 2:
            d = run("files", NULL, lit(""), EXEC_LIMIT_MS, 1000);
            CHECK(ended_with(&d, 0, 0) && only_normal_files(d.out), "files of another thread");
            break;
        default:
            d = run("sleep", NULL, lit(""), 50, 1000);
            CHECK(ended_with(&d, -1, SIGKILL) && d.timed_out, "time limit");
        }
        kr_exec_done_drop(&d);
        KrStr message = kr_err_text(i % 2u == 0 ? ENOENT : EACCES);
        CHECK(is(message, i % 2u == 0 ? "No such file or directory" : "Permission denied"), "error text");
        kr_str_drop(&message);
    }
    return NULL;
}

static void threads(void) {
    pthread_t t[8];
    int before = open_files();
    for (size_t i = 0; i < 8; i++) {
        CHECK(pthread_create(&t[i], NULL, use_exec, (void*)(uintptr_t)i) == 0, "start");
    }
    for (size_t i = 0; i < 8; i++) pthread_join(t[i], NULL);
    CHECK(open_files() == before, "a file was left open");
}

/* ---- more_files ---- */

/* On macOS, ThreadSanitizer itself can get stuck if one thread calls `fork` while others run,
 * also in a program that has nothing to do with this one. */
#define FORK_CAN_HANG false
#if defined(__APPLE__) && defined(__has_feature)
#if __has_feature(thread_sanitizer)
#undef FORK_CAN_HANG
#define FORK_CAN_HANG true
#endif
#endif

static void check_limit(const struct rlimit* wanted) {
    char text[64];
    snprintf(text, sizeof(text), "%llu %llu", (unsigned long long)wanted->rlim_cur,
             (unsigned long long)wanted->rlim_max);
    KrExecDone d = run("limit", NULL, lit(""), EXEC_LIMIT_MS, SIZE_MAX);
    CHECK(ended_with(&d, 0, 0) && is(d.out, text), "the limit of the other program");
    kr_exec_done_drop(&d);
}

/* This program can open more files, but the ones it starts get the limit from before. They
 * then start in another way, so everything else has to work again. */
static void more_files(void) {
    struct rlimit few;
    struct rlimit now;
    CHECK(getrlimit(RLIMIT_NOFILE, &few) == 0, "getrlimit");
    few.rlim_cur = 200;
    CHECK(setrlimit(RLIMIT_NOFILE, &few) == 0, "setrlimit");
    check_limit(&few);
    kr_sys_more_files();
    CHECK(getrlimit(RLIMIT_NOFILE, &now) == 0, "getrlimit");
    CHECK(now.rlim_cur >= 10240 && now.rlim_max == few.rlim_max, "more files");
    if (now.rlim_max >= KR_SYS_FILES_MOST) CHECK(now.rlim_cur > 65536, "as many as possible");
    check_limit(&few);
    exec_all();
    if (!FORK_CAN_HANG) threads();
    check_limit(&few);
    struct rlimit after;
    CHECK(getrlimit(RLIMIT_NOFILE, &after) == 0 && after.rlim_cur == now.rlim_cur, "it did not change");
}

/* ---- starts ---- */

#define STARTS 20 /* for each thread */
#define STARTS_ALL (8 * STARTS)
#define STARTS_WAIT_NS INT64_C(15000000000)

static atomic_int* starts_done; /* two processes use it */

static void* start_programs(void* arg) {
    char* args[] = {(char*)(uintptr_t)self, "child", "exit", "7", NULL};
    for (int i = 0; i < STARTS; i++) {
        if ((uintptr_t)arg % 2u == 0) {
            KrExecDone d = run("exit", "7", lit(""), EXEC_LIMIT_MS, 1000);
            CHECK(ended_with(&d, 7, 0), "exit code");
            kr_exec_done_drop(&d);
        } else {
            pid_t pid;
            int status;
            CHECK(posix_spawn(&pid, self, NULL, NULL, args, environ) == 0, "posix_spawn");
            CHECK(waitpid(pid, &status, 0) == pid && WIFEXITED(status), "waitpid");
            CHECK(WEXITSTATUS(status) == 7, "exit code");
        }
        atomic_fetch_add(starts_done, 1);
    }
    /* Under Rosetta, a thread that ends while another one makes a process can stop them all, also
     * without any code of ours. */
    while (atomic_load(starts_done) < STARTS_ALL) kr_time_sleep_ms(20);
    return NULL;
}

/* `posix_spawn` holds a lock of glibc for a moment. A process that `kr_exec` makes in this
 * moment must not wait for it, because it could wait forever. Under an emulator all of this can
 * take very long, so it only counts as stuck if no program has ended for a while. Another
 * process watches that, because no thread here may be able to. */
static void starts(void) {
    if (FORK_CAN_HANG) return;
    void* both = mmap(NULL, sizeof(*starts_done), PROT_READ | PROT_WRITE, MAP_SHARED | MAP_ANON, -1, 0);
    CHECK(both != MAP_FAILED, "mmap");
    starts_done = (atomic_int*)both;
    pid_t pid = fork();
    CHECK(pid >= 0, "fork");
    if (pid == 0) {
        pthread_t t[8];
        struct rlimit few;
        CHECK(getrlimit(RLIMIT_NOFILE, &few) == 0, "getrlimit");
        few.rlim_cur = 200;
        CHECK(setrlimit(RLIMIT_NOFILE, &few) == 0, "setrlimit");
        kr_sys_more_files();
        CHECK(atomic_load(&kr_sys_files_before) == 200, "`kr_exec` must not use `posix_spawn` now");
        for (size_t i = 0; i < 8; i++) {
            CHECK(pthread_create(&t[i], NULL, start_programs, (void*)(uintptr_t)i) == 0, "start");
        }
        for (size_t i = 0; i < 8; i++) pthread_join(t[i], NULL);
        exit(0);
    }
    int64_t since = kr_time_timer_ns();
    int before = 0;
    int status;
    while (waitpid(pid, &status, WNOHANG) == 0) {
        int done = atomic_load(starts_done);
        if (done != before) since = kr_time_timer_ns();
        before = done;
        if (kr_time_timer_ns() - since > STARTS_WAIT_NS) {
            kill(pid, SIGKILL);
            fprintf(stderr, "FAILED: stuck after %d of %d programs\n", done, STARTS_ALL);
            exit(1);
        }
        kr_time_sleep_ms(20);
    }
    CHECK(WIFEXITED(status) && WEXITSTATUS(status) == 0, "all threads");
    CHECK(atomic_load(starts_done) == STARTS_ALL, "all programs");
    munmap(both, sizeof(*starts_done));
}

/* ---- Random bytes ---- */

#define IDS 4096

static int by_bytes(const void* a, const void* b) { return memcmp(a, b, 16); }

static void random_ids(void) {
    static uint8_t ids[IDS][16];
    int ones[128] = {0};
    CHECK(kr_sys_random_bytes(0).ptr == NULL, "none");
    for (size_t i = 0; i < IDS; i++) {
        KrStr id = kr_sys_random_bytes(16);
        CHECK(id.len == 16, "as many as asked for");
        memcpy(ids[i], id.ptr, 16);
        kr_str_drop(&id);
        for (int bit = 0; bit < 128; bit++) ones[bit] += ids[i][bit / 8] >> (bit % 8) & 1;
    }
    /* By chance, this would only fail once in many million runs. */
    for (int bit = 0; bit < 128; bit++) CHECK(abs(ones[bit] - IDS / 2) < IDS / 16, "half of the bits are set");
    qsort(ids, IDS, 16, by_bytes);
    for (size_t i = 1; i < IDS; i++) CHECK(memcmp(ids[i - 1], ids[i], 16) != 0, "an ID came twice");

    /* A copy of this program must not go on with the same ones. */
    int ends[2];
    CHECK(pipe(ends) == 0, "pipe");
    pid_t pid = fork();
    KrStr id = kr_sys_random_bytes(16);
    if (pid == 0) _exit(kr_sys_write_all(ends[1], view(&id)));
    close(ends[1]);
    KrStr other;
    CHECK(kr_sys_read_all(ends[0], 16, 16, &other) == 0 && other.len == 16, "the copy");
    CHECK(waitpid(pid, NULL, 0) == pid, "wait");
    CHECK(!kr_str_eq(id, other), "the copy has the same ID");
    kr_str_drop(&id);
    kr_str_drop(&other);
    close(ends[0]);
}

static void random_many(void) {
    /* More than Linux gives at once. */
    const size_t len = 34000000;
    size_t counts[256] = {0};
    KrStr all = kr_sys_random_bytes(len);
    for (size_t i = len - 1000000; i < len; i++) counts[all.ptr[i]]++;
    for (int i = 0; i < 256; i++) CHECK(counts[i] > 3000 && counts[i] < 5000, "the last ones are random too");
    kr_str_drop(&all);
}

static void random_all(void) {
    random_ids();
    random_many();
#if defined(__linux__)
    int before = open_files();
    for (random_answers = 1; random_answers <= 2; random_answers++) random_ids();
    CHECK(open_files() == before, "a file was left open");
#endif
}

static KrStr cwd(void) {
    KrStr path;
    int err = kr_os_cwd(&path);
    if (err != 0) fprintf(stderr, "error %d\n", err);
    CHECK(err == 0, "the current folder");
    return path;
}

static void environment(void) {
    static char* own[] = {"B=2",    "A=1",      "A=again",           "=x", "nothing", "A_B=3",
                          "EMPTY=", "PATH=a=b", "\xc3\xa9=\xc3\xbc", NULL};
    static char* bad_value[] = {"A=1", "B=\xff", NULL};
    static char* bad_name[] = {"A=1", "\xff=1", NULL};
    static char* nothing[] = {NULL};
    static const char* const wanted[][2] = {
        {"A", "1"}, {"A_B", "3"}, {"B", "2"}, {"EMPTY", ""}, {"PATH", "a=b"}, {"\xc3\xa9", "\xc3\xbc"},
    };
    char** before = environ;
    KrStrs names;
    KrStrs values;
    CHECK(kr_os_env_all(&names, &values) == 0 && names.len > 0 && names.len == values.len, "all variables");
    for (size_t i = 0; i < names.len; i++) {
        bool found;
        KrStr value;
        CHECK(kr_env_get(view(&names.data[i]), &found, &value) == 0 && found, "one of them");
        CHECK(kr_str_eq(value, values.data[i]), "another value than for one");
        kr_str_drop(&value);
    }
    kr_strs_drop(&names);
    kr_strs_drop(&values);

    environ = own;
    CHECK(kr_os_env_all(&names, &values) == 0, "all variables");
    CHECK(names.len == 6 && values.len == 6, "how many");
    for (size_t i = 0; i < 6; i++) {
        CHECK(is(names.data[i], wanted[i][0]) && is(values.data[i], wanted[i][1]), "a wrong variable");
    }
    kr_strs_drop(&names);
    kr_strs_drop(&values);
    char** const bad[] = {bad_value, bad_name};
    for (size_t i = 0; i < 2; i++) {
        environ = bad[i];
        CHECK(kr_os_env_all(&names, &values) == KR_ERR_NOT_TEXT, "not text");
        CHECK(names.data == NULL && values.data == NULL, "something is left");
    }
    char** const none[] = {nothing, NULL};
    for (size_t i = 0; i < 2; i++) {
        environ = none[i];
        CHECK(kr_os_env_all(&names, &values) == 0 && names.len == 0 && values.len == 0, "no variables");
    }
    environ = before;
}

static void hostname(void) {
    struct utsname system;
    KrStr name;
    CHECK(uname(&system) == 0 && kr_os_hostname(&name) == 0, "the name of the computer");
    CHECK(is(name, system.nodename), "the name of the computer");
    kr_str_drop(&name);
}

#if defined(__linux__)
static void small_file(const char* name, const char* text) {
    char folder[200];
    snprintf(folder, sizeof(folder), "%s", name);
    for (char* c = strchr(folder, '/'); c != NULL; c = strchr(c + 1, '/')) {
        *c = 0;
        CHECK(mkdir(folder, 0700) == 0 || errno == EEXIST, "folder");
        *c = '/';
    }
    FILE* f = fopen(name, "w");
    CHECK(f != NULL && fputs(text, f) >= 0 && fclose(f) == 0, "file");
}

static int64_t limit_of(const char* mine) {
    small_file("mine", mine);
    return kr_os_cpu_limit("groups", "mine");
}

static int64_t memory_of(const char* mine) {
    small_file("mine", mine);
    return kr_sys_memory_limit("groups", "mine");
}

static void memory_limits(void) {
    const int64_t none = INT64_MAX;
    CHECK(kr_sys_memory_limit("groups", "nothing") == none, "a system without groups");
    CHECK(memory_of("0::/m/n\n") == none, "no files");
    /* v2 */
    small_file("groups/m/n/memory.max", "max\n");
    CHECK(memory_of("0::/m/n\n") == none, "no limit");
    small_file("groups/m/memory.max", "5368709120\n");
    CHECK(memory_of("0::/m/n\n") == INT64_C(5368709120), "the group around it");
    small_file("groups/m/n/memory.max", "1000");
    CHECK(memory_of("0::/m/n\n") == 1000 && memory_of("0::/m") == INT64_C(5368709120), "the least of them");
    /* v1 */
    const char* both = "7:cpuset:/a\n5:memory:/o/p\n4:cpu,cpuacct:/c/d\n0::/m/n\n";
    CHECK(memory_of(both) == none, "v1 has it, and no limit");
    small_file("groups/memory/o/p/memory.limit_in_bytes", "9223372036854771712\n");
    small_file("groups/memory/o/memory.limit_in_bytes", "2000\n");
    CHECK(memory_of(both) == 2000, "v1");
    CHECK(memory_of("5:memory:\n0::/m/n\n") == 1000, "a line without a group");
    /* A file that is too large says nothing. Half of it could say something else. */
    char text[9000];
    memset(text, '\n', sizeof(text));
    memcpy(text, "0::/m/n\n", 8);
    text[8191] = 0;
    CHECK(memory_of(text) == 1000, "it just fits");
    text[8191] = '\n';
    text[8192] = 0;
    CHECK(memory_of(text) == none, "it does not fit");
}

/* The limits of a container, in the two ways that Linux has for it. */
static void cpu_limits(void) {
    const int64_t none = INT64_MAX;
    int next = dup(0);
    CHECK(next > 0 && close(next) == 0, "the next number of a file");
    CHECK(kr_os_cpu_limit("groups", "nothing") == none, "a system without groups");
    CHECK(limit_of("") == none && limit_of("0::") == none && limit_of("\n\n0:\n:") == none, "no group");
    CHECK(limit_of("0::/a/b\n") == none, "no files");
    /* v2 */
    small_file("groups/a/b/cpu.max", "max 100000\n");
    CHECK(limit_of("0::/a/b\n") == none, "no limit");
    small_file("groups/a/cpu.max", "350000 100000\n");
    CHECK(limit_of("0::/a/b\n") == 3, "the group around it, rounded down");
    CHECK(limit_of("0::/a/gone/too\n") == 3, "a group that is not there");
    CHECK(limit_of("0::/other\n") == none, "another group");
    small_file("groups/a/b/cpu.max", "50000 100000\n");
    CHECK(limit_of("0::/a/b\n") == 0 && limit_of("0::/a\n") == 3, "less than one");
    small_file("groups/a/b/cpu.max", "800000 100000");
    CHECK(limit_of("0::/a/b") == 3, "the least of them, without the end of the line");
    small_file("groups/cpu.max", "200000 100000\n");
    CHECK(limit_of("0::/a/b\n") == 2 && limit_of("0::/\n") == 2, "the first group");
    const char* const bad[] = {"", "\n", "100000", "100000 0", "0 100000", "-5 100000", "100000 -1", "x y"};
    for (size_t i = 0; i < sizeof(bad) / sizeof(bad[0]); i++) {
        small_file("groups/bad/cpu.max", bad[i]);
        CHECK(limit_of("0::/bad\n") == 2, "a file that says nothing");
    }
    /* v1 */
    const char* both = "7:cpuset:/a\n4:cpu,cpuacct:/c/d\n0::/a/b\n";
    small_file("groups/cpu,cpuacct/c/d/cpu.cfs_quota_us", "-1\n");
    small_file("groups/cpu,cpuacct/c/d/cpu.cfs_period_us", "100000\n");
    CHECK(limit_of(both) == none, "v1 has the processors, and no limit");
    small_file("groups/cpu,cpuacct/c/cpu.cfs_quota_us", "590000\n");
    CHECK(limit_of(both) == none, "only one of the files");
    small_file("groups/cpu,cpuacct/c/cpu.cfs_period_us", "100000\n");
    CHECK(limit_of(both) == 5, "v1, the group around it");
    CHECK(limit_of("0::/a/b\n4:cpuacct,cpu:/c/d\n") == 5, "in another order");
    CHECK(limit_of("4:cpuset,cpuacct:/c/d\n0::/a/b\n") == 2, "names that only start in the same way");
    small_file("groups/cpu/c/cpu.cfs_quota_us", "400000\n");
    small_file("groups/cpu/c/cpu.cfs_period_us", "100000\n");
    CHECK(limit_of(both) == 4, "the usual name comes first");
    /* A name that is too long must not become another one. */
    char name[5000];
    memset(name, 'a', sizeof(name) - 1);
    name[sizeof(name) - 1] = 0;
    memcpy(name, "0::/", 4);
    CHECK(limit_of(name) == none, "a very long name");
    int fd = dup(0);
    CHECK(fd == next && close(fd) == 0, "no file was left open");
}
#endif

static void here(void) {
    environment();
    hostname();
    KrStr start = cwd();
    CHECK(start.len > 0 && start.ptr[0] == '/', "a full path");
    KrStrView from = view(&start);

    CHECK(kr_os_chdir(lit("missing")) == ENOENT, "it is not there");
    CHECK(kr_os_chdir(lit("")) == ENOENT, "no name");
    CHECK(kr_os_chdir((KrStrView){(const uint8_t*)"a\0b", 3}) == KR_ERR_ZERO_BYTE, "a zero byte");
    CHECK(kr_fs_write(lit("file"), lit("x")) == 0, "write");
    CHECK(kr_os_chdir(lit("file")) == ENOTDIR, "not a folder");
    KrStr now = cwd();
    CHECK(kr_strview_eq(view(&now), from), "still in the same folder");
    kr_str_drop(&now);

    /* Longer than what it tries first. */
    char name[101];
    memset(name, 'n', 100);
    name[100] = 0;
    for (int i = 0; i < 5; i++) {
        CHECK(mkdir(name, 0700) == 0 && kr_os_chdir(lit(name)) == 0, "into a new folder");
        now = cwd();
        CHECK(now.len == start.len + (size_t)(i + 1) * 101u, "one more");
        CHECK(kr_text_starts_with(view(&now), from) && kr_text_ends_with(view(&now), lit(name)), "below");
        kr_str_drop(&now);
    }
    for (int i = 0; i < 5; i++) {
        CHECK(kr_os_chdir(lit("..")) == 0 && rmdir(name) == 0, "back");
    }

    KrStr none;
    CHECK(mkdir("gone", 0700) == 0 && kr_os_chdir(lit("gone")) == 0 && rmdir("../gone") == 0, "a folder that goes");
    CHECK(kr_os_cwd(&none) == ENOENT && none.ptr == NULL, "it is gone");
    CHECK(kr_os_chdir(from) == 0, "back by its full path");
#if defined(__linux__) /* macOS only has names that are UTF-8 */
    CHECK(mkdir("caf\xe9", 0700) == 0 && chdir("caf\xe9") == 0, "a name that is not text");
    CHECK(kr_os_cwd(&none) == KR_ERR_NOT_TEXT && none.ptr == NULL, "not text");
    CHECK(kr_os_chdir(from) == 0 && rmdir("caf\xe9") == 0, "back");
#endif
    now = cwd();
    CHECK(kr_strview_eq(view(&now), from), "where it started");
    kr_str_drop(&now);
    kr_str_drop(&start);

    CHECK(kr_os_pid() == getpid() && kr_os_pid() > 0, "this program");
    CHECK(kr_os_cpu_count() >= 1 && kr_os_cpu_count() <= sysconf(_SC_NPROCESSORS_CONF), "processors");
#if defined(__linux__)
    /* Only one of those that it may use. */
    cpu_set_t set;
    CHECK(sched_getaffinity(0, sizeof(set), &set) == 0, "affinity");
    int one = 0;
    while (!CPU_ISSET(one, &set)) one++;
    CPU_ZERO(&set);
    CPU_SET(one, &set);
    CHECK(sched_setaffinity(0, sizeof(set), &set) == 0 && kr_os_cpu_count() == 1, "only one");
    cpu_limits();
    memory_limits();
#endif
}

int main(int argc, char** argv) {
    kr_os_start(argc, argv);
    self = argv[0];
    const char* mode = argc > 1 ? argv[1] : "";
    if (strcmp(mode, "child") == 0 && argc > 2) return child(argv[2], argc - 3, argv + 3);
    if (strcmp(mode, "fs") == 0) fs();
    else if (strcmp(mode, "clock") == 0) clocks();
    else if (strcmp(mode, "exec") == 0) exec_all();
    else if (strcmp(mode, "more_files") == 0) more_files();
    else if (strcmp(mode, "starts") == 0) starts();
    else if (strcmp(mode, "random") == 0) random_all();
    else if (strcmp(mode, "closed") == 0) closed();
    else if (strcmp(mode, "interrupts") == 0) interrupts();
    else if (strcmp(mode, "threads") == 0) threads();
    else if (strcmp(mode, "here") == 0) here();
    else if (strcmp(mode, "args") == 0) {
        KrStrs args;
        int err = kr_os_args(&args);
        printf("%d", err);
        for (size_t i = 1; i < args.len; i++) {
            printf("[");
            write_str(args.data[i]);
            printf("]");
        }
        kr_strs_drop(&args);
    } else if (strcmp(mode, "env") == 0 && argc > 2) {
        bool found;
        KrStr value;
        int err = kr_env_get(lit(argv[2]), &found, &value);
        printf("%d %d [", err, found);
        write_str(value);
        printf("]");
        kr_str_drop(&value);
    } else if (strcmp(mode, "lines") == 0 && argc > 2) {
        bool got = true;
        while (got) {
            KrStr line;
            int err = kr_os_read_line((size_t)atol(argv[2]), &got, &line);
            printf("%d %d [", err, got);
            write_str(line);
            printf("]\n");
            kr_str_drop(&line);
        }
    } else if (strcmp(mode, "rest") == 0 && argc > 2) {
        for (int i = 0; i < 2; i++) { /* the second time, nothing is left */
            KrStr all;
            int err = kr_os_read_stdin((size_t)atol(argv[2]), &all);
            uint32_t sum = 0;
            for (size_t k = 0; k < all.len; k++) sum = sum * 31u + all.ptr[k];
            printf("%d %zu %u\n", err, all.len, sum);
            kr_str_drop(&all);
        }
    } else if (strcmp(mode, "text") == 0 && argc > 2) {
        bool got;
        KrStr line;
        CHECK(kr_os_read_line(100, &got, &line) == 0, "read a line");
        write_str(line);
        kr_str_drop(&line);
        int err = kr_os_read_stdin_text((size_t)atol(argv[2]), &line);
        printf("|%d [", err);
        write_str(line);
        printf("]");
        kr_str_drop(&line);
    } else if (strcmp(mode, "ask") == 0) {
        bool got;
        KrStr line;
        printf("Name? ");
        CHECK(kr_os_read_line(100, &got, &line) == 0, "read a line");
        write_str(line);
        kr_str_drop(&line);
    } else if (strcmp(mode, "exit") == 0 && argc > 2) {
        printf("printed");
        kr_print_error(lit("error"));
        kr_os_exit(atoll(argv[2]));
    } else {
        fprintf(stderr, "usage: see the top of os_test.c\n");
        return 2;
    }
    return 0;
}
