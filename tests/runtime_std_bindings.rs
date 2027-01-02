use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn kraken_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kraken")
}

fn temp_dir(name: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "kraken_std_rt_{name}_{}_{id}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn build_program(dir: &Path, src: &str) -> PathBuf {
    let kr_path = dir.join("main.kr");
    let bin_path = dir.join("app");
    fs::write(&kr_path, src).expect("write main.kr");
    let out = Command::new(kraken_bin())
        .arg("build")
        .arg(&kr_path)
        .arg("-o")
        .arg(&bin_path)
        .output()
        .expect("invoke kraken build");
    assert!(
        out.status.success(),
        "kraken build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    bin_path
}

fn emit_c_output(dir: &Path, src: &str) -> String {
    let kr_path = dir.join("emit.kr");
    fs::write(&kr_path, src).expect("write emit.kr");
    let out = Command::new(kraken_bin())
        .arg("emit-c")
        .arg(&kr_path)
        .output()
        .expect("invoke kraken emit-c");
    assert!(
        out.status.success(),
        "kraken emit-c failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).expect("utf-8 C output")
}

#[test]
fn std_os_args_env_read_line_eprint_and_exit() {
    let dir = temp_dir("os");

    // 1. args, env (present, empty, missing), read_line loop until EOF, eprint, exit(0).
    let bin = build_program(
        &dir,
        r#"
import "std/os"

fn main() {
    let argv = os.args()
    print(argv.len(), argv[1], argv[2])

    let present = os.env("KRAKEN_TEST_VAR") else str("MISSING")
    let empty = os.env("KRAKEN_TEST_EMPTY") else str("MISSING")
    let missing = os.env("KRAKEN_TEST_ABSENT_XYZ")
    print(present, empty.len(), missing.is_none())

    let mut lines: [str] = []
    while true {
        let opt = os.read_line() else err {
            os.eprint(&err)
            os.exit(9)
            return
        }
        let line = opt else { break }
        lines.push(line)
    }
    print(lines)
    os.eprint("err-line-one")
    os.eprint("err-line-two")
}
"#,
    );

    let mut child = Command::new(&bin)
        .args(["alpha", "beta-42"])
        .env("KRAKEN_TEST_VAR", "hello-env")
        .env("KRAKEN_TEST_EMPTY", "")
        .env_remove("KRAKEN_TEST_ABSENT_XYZ")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn os test binary");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"first line\nsecond\r\n\nlast-no-nl")
        .expect("write stdin");
    let out = child.wait_with_output().expect("wait os test binary");
    assert!(
        out.status.success(),
        "os binary failed: status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "3 alpha beta-42\nhello-env 0 true\n[\"first line\", \"second\", \"\", \"last-no-nl\"]\n"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "err-line-one\nerr-line-two\n"
    );

    // 2. read_line_max rejects lines exceeding cap, and exit(42) returns exact exit code 42.
    let dir2 = temp_dir("os_exit");
    let bin2 = build_program(
        &dir2,
        r#"
import { read_line_max, eprint, exit } from "std/os"

fn main() {
    let first = read_line_max(4) else err {
        eprint(&f"unexpected: {err}")
        exit(1)
        return
    }
    print(first)
    let _ = read_line_max(4) else err {
        print("too-long:", err)
        exit(42)
        return
    }
    exit(0)
}
"#,
    );
    let mut child2 = Command::new(&bin2)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn os_exit binary");
    child2
        .stdin
        .as_mut()
        .unwrap()
        .write_all(b"abcd\nabcdefg\n")
        .expect("write stdin");
    let out2 = child2.wait_with_output().expect("wait os_exit binary");
    assert_eq!(out2.status.code(), Some(42));
    assert_eq!(
        String::from_utf8_lossy(&out2.stdout),
        "\"abcd\"\ntoo-long: Larger than allowed\n"
    );

    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&dir2);
}

#[test]
fn std_clock_time_sleep_and_dates() {
    let dir = temp_dir("clock");
    let bin = build_program(
        &dir,
        r#"
import "std/clock"

fn main() {
    let now = clock.now_ms()
    let t0 = clock.monotonic_ns()
    clock.sleep_ms(15)
    let t1 = clock.monotonic_ns()
    print(now > 1_000_000_000_000)
    print(t1 - t0 >= 10_000_000)
    print(clock.iso_text(0))
    print(clock.http_date(0))
    print(clock.iso_text(1700000000123))
    print(clock.http_date(1700000000123))
}
"#,
    );
    let out = Command::new(&bin).output().expect("run clock binary");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "clock binary failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "true\n",
            "true\n",
            "1970-01-01T00:00:00.000Z\n",
            "Thu, 01 Jan 1970 00:00:00 GMT\n",
            "2023-11-14T22:13:20.123Z\n",
            "Tue, 14 Nov 2023 22:13:20 GMT\n",
        )
    );
}

#[test]
fn std_clock_reads_dates() {
    let dir = temp_dir("dates");
    let bin = build_program(
        &dir,
        r#"
import "std/clock"

fn show(ms: int?) -> str {
    let ms = ms else { return str("none") }
    return clock.iso_text(ms)
}

fn main() {
    print("right")
    for text in [
        "2026-12-24T20:03:00.123Z", "2026-12-24t20:03:00z", "2026-12-24 20:03:00Z", "2026-12-24",
        "2026-12-24T21:33:00+01:30", "2026-12-24T12:03:00-08:00", "2026-12-24T20:03:00-00:00",
        "2026-12-24T20:03:00.5Z", "2026-12-24T20:03:00.1239999999999999999999999Z", "2024-02-29T00:00:00Z",
        "2016-12-31T23:59:60Z", "0000-01-01T00:00:00Z", "9999-12-31T23:59:59.999Z", "1969-12-31T23:59:59.999Z",
    ] { print(show(clock.parse_iso(text))) }
    for text in [
        "Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994",
        "Wed Nov 16 08:49:37 1994", "Sat, 31 Dec 2016 23:59:60 GMT", "Tuesday, 29-Feb-00 00:00:00 GMT",
    ] { print(show(clock.parse_http_date(text))) }

    print("wrong")
    for text in [
        "", "2026", "2026-12-2", "2026-12-241", "2026-13-01", "2026-00-01", "2026-12-00", "2026-02-29",
        "1900-02-29", "2026-04-31", "2026/12/24", "+026-12-24", "2026-12-24T", "2026-12-24T20:03Z",
        "2026-12-24T20:03:00", "2026-12-24T24:00:00Z", "2026-12-24T20:60:00Z", "2026-12-24T20:03:61Z",
        "2026-12-24T20:03:00.Z", "2026-12-24T20:03:00,5Z", "2026-12-24T20:03:00.5", "2026-12-24T20:03:00Z ",
        "2026-12-24T20:03:00+24:00", "2026-12-24T20:03:00+01:60", "2026-12-24T20:03:00+0100",
        "2026-12-24T20:03:00 01:00", "2026-12-24T20:03:00+01", "2026-12-24X20:03:00Z", " 2026-12-24",
        "2026-12-2é", "202é-12-24", "2026-12-24T20:03:0éZ", "٢٠٢٦-12-24",
    ] {
        if clock.parse_iso(text).is_some() { print("read as a date:", text) }
    }
    for text in [
        "", ", ", "GMT", "2026-12-24", "Sun, 06 Nov 1994 08:49:37", "Sun, 06 Nov 1994 08:49:37 UTC",
        "Sun, 6 Nov 1994 08:49:37 GMT", "Sun, 31 Nov 1994 08:49:37 GMT", "Sun, 06 nov 1994 08:49:37 GMT",
        "Sun, 06 Nov 1994 24:49:37 GMT", "Sun, 06 Nov 1994 08:49:37 GMT ", "Sun,  6 Nov 1994 08:49:37 GMT",
        "Xyz, 06 Nov 1994 08:49:37 GMT", "Sunday, 06 Nov 1994 08:49:37 GMT", "Sun, 06-Nov-94 08:49:37 GMT",
        "Sun, 06-Nov-1994 08:49:37 GMT", "Sun, 06 Nov 1994-08:49:37 GMT", "Sun, 06 anF 1994 08:49:37 GMT",
        "Sun Nov 6 08:49:37 1994", "Sun Nov 06 08:49:37 94", "Sunday Nov 6 08:49:37 1994",
        "Sun Nov 31 08:49:37 1994", "Sun Nov  6 08:49:37 199é", "é, 06 Nov 1994 08:49:37 GMT",
    ] {
        if clock.parse_http_date(text).is_some() { print("read as a date:", text) }
    }

    print("there and back")
    // Every 1,000 hours and a bit from the year 0 to 9999.
    let mut ms = -62167219200000
    while ms < 253402300800000 {
        if (clock.parse_iso(&clock.iso_text(ms)) else 1) != ms { print("ISO", ms, clock.iso_text(ms)) }
        let second = ms - (ms % 1000 + 1000) % 1000
        if (clock.parse_http_date(&clock.http_date(ms)) else 1) != second { print("HTTP", ms, clock.http_date(ms)) }
        ms += 3600061001
    }
    print("done")
}
"#,
    );
    let out = Command::new(&bin).output().expect("run dates binary");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "right
2026-12-24T20:03:00.123Z
2026-12-24T20:03:00.000Z
2026-12-24T20:03:00.000Z
2026-12-24T00:00:00.000Z
2026-12-24T20:03:00.000Z
2026-12-24T20:03:00.000Z
2026-12-24T20:03:00.000Z
2026-12-24T20:03:00.500Z
2026-12-24T20:03:00.123Z
2024-02-29T00:00:00.000Z
2017-01-01T00:00:00.000Z
0000-01-01T00:00:00.000Z
9999-12-31T23:59:59.999Z
1969-12-31T23:59:59.999Z
1994-11-06T08:49:37.000Z
1994-11-06T08:49:37.000Z
1994-11-06T08:49:37.000Z
1994-11-16T08:49:37.000Z
2017-01-01T00:00:00.000Z
2000-02-29T00:00:00.000Z
wrong
there and back
done
"
    );
    assert!(out.status.success());
    let _ = fs::remove_dir_all(&dir);
}

/// A year with two digits is the one from 49 years ago to 50 years ahead. The clock is moved to the first and the last
/// moments of a year, because a year that is only roughly right is wrong there.
#[test]
fn std_clock_reads_years_with_two_digits() {
    let dir = temp_dir("two_digits");
    let source = emit_c_output(
        &dir,
        r#"
import "std/clock"

fn main() {
    let now = clock.iso_text(clock.now_ms())
    let mut this_year = 0
    for byte in now[0..4].bytes() { this_year = this_year * 10 + (byte - 48) as int }
    for year in this_year - 49..this_year + 51 {
        let two = year % 100 < 10 ? f"0{year % 100}" : f"{year % 100}"
        let ms = clock.parse_http_date(&f"Monday, 15-Jun-{two} 12:00:00 GMT") else 0
        let found = clock.iso_text(ms)
        if found != f"{year}-06-15T12:00:00.000Z" { print("wrong at", now, year, found) }
    }
    print(now)
}
"#,
    );
    let head = "static int64_t kr_time_now_ms(void) {\n";
    assert_eq!(source.matches(head).count(), 1);
    let moved = format!("{head}    if (getenv(\"NOW\")) return atoll(getenv(\"NOW\"));\n");
    fs::write(dir.join("moved.c"), source.replace(head, &moved)).unwrap();
    let built = Command::new("clang")
        .args(["-std=c11", "-fwrapv", "-w", "-O1", "moved.c", "-o", "moved", "-lm"])
        .current_dir(&dir)
        .output()
        .unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    for (now, shown) in [
        ("1798761599999", "2026-12-31T23:59:59.999Z"),
        ("1798761600000", "2027-01-01T00:00:00.000Z"),
        ("1830297600000", "2028-01-01T00:00:00.000Z"),
        ("1861919999999", "2028-12-31T23:59:59.999Z"),
        ("4102444799999", "2099-12-31T23:59:59.999Z"),
        ("4102444800000", "2100-01-01T00:00:00.000Z"),
    ] {
        let out = Command::new(dir.join("moved")).env("NOW", now).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), format!("{shown}\n"));
    }
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn std_fs_full_lifecycle_and_binary_bytes() {
    let dir = temp_dir("fs");
    let bin = build_program(
        &dir,
        r#"
import "std/fs"
import read_file from "std/fs"

fn main() {
    let root = fs.make_temp_dir() else err {
        print("temp err:", err)
        return
    }
    let nested = f"{root}/a/b"
    fs.mkdir_all(&nested) else err {
        print("mkdir err:", err)
        return
    }
    print(fs.exists(&nested), fs.is_dir(&nested), fs.is_file(&nested))

    let f1 = f"{nested}/hello.txt"
    fs.write_file(&f1, "hello") else err { print(err); return }
    fs.append_file(&f1, " world") else err { print(err); return }
    let txt1 = fs.read_file(&f1) else err { print(err); return }
    let txt2 = read_file(&f1) else err { print(err); return }
    print(fs.exists(&f1), fs.is_file(&f1), fs.is_dir(&f1), txt1 == txt2, txt1)

    // Raw binary bytes including NUL and invalid UTF-8 bytes
    let bin_path = f"{nested}/raw.bin"
    let raw: [u8] = [0u8, 1u8, 255u8, 128u8, 0u8, 42u8]
    fs.write_bytes(&bin_path, &raw) else err { print(err); return }
    let got_raw = fs.read_bytes(&bin_path) else err { print(err); return }
    print(got_raw == raw, got_raw)

    // Reading non-UTF-8 file via read_file fails cleanly
    let _ = fs.read_file(&bin_path) else err {
        print("non-utf8:", err)
        // continue below via rename & list_dir check
        let f2 = f"{nested}/renamed.txt"
        fs.rename(&f1, &f2) else e2 { print(e2); return }
        let entries = fs.list_dir(&nested) else e2 { print(e2); return }
        print(entries)

        let rp = fs.real_path(&f2) else e2 { print(e2); return }
        print(rp.ends_with("/a/b/renamed.txt"))

        // Function value pointing to std/fs::exists works too
        let check_exists = fs.exists
        print(check_exists(&f2), check_exists(&f1))

        // Missing file error handling
        let _ = fs.read_file(&f1) else miss {
            print("missing-ok:", !miss.is_empty())
            // Clean up
            fs.remove(&f2) else e3 { print(e3); return }
            fs.remove(&bin_path) else e3 { print(e3); return }
            fs.remove(&nested) else e3 { print(e3); return }
            let parent = f"{root}/a"
            fs.remove(&parent) else e3 { print(e3); return }
            fs.remove(&root) else e3 { print(e3); return }
            print("cleaned:", !fs.exists(&root))
            return
        }
        return
    }
    print("unexpected utf8 success")
}
"#,
    );
    let out = Command::new(&bin).output().expect("run fs binary");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "fs binary failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "true true false\n",
            "true true false true hello world\n",
            "true [0, 1, 255, 128, 0, 42]\n",
            "non-utf8: Not valid UTF-8 text\n",
            "[\"raw.bin\", \"renamed.txt\"]\n",
            "true\n",
            "true false\n",
            "missing-ok: true\n",
            "cleaned: true\n",
        )
    );
}

/// Files of more than 64 MiB, and files in pieces.
#[test]
fn std_fs_large_files_and_pieces() {
    let dir = temp_dir("pieces");
    fs::write(dir.join("words.txt"), "one two three").unwrap();
    fs::write(dir.join("empty.txt"), "").unwrap();
    // It takes no place on the disk.
    let large = fs::File::create(dir.join("large.bin")).unwrap();
    large.set_len(70 << 20).unwrap();
    let src = r#"
import "std/fs"
import { File } from "std/fs"

fn size(path: &str, max: usize) -> usize fails str {
    let mut file = try fs.open(path)
    let mut part: [u8] = []
    let mut all = 0usize
    while (try file.read(&mut part, max)) > 0 {
        all += part.len()
        part.clear()
    }
    return all
}

fn rest(file: File, start: [u8]) -> [u8] fails str {
    let mut file = file
    let mut all = start
    while (try file.read(&mut all, 5)) > 0 {}
    return all
}

fn words() fails str {
    let mut file = try fs.open("words.txt")
    let mut start: [u8] = [62u8]
    print(try file.read(&mut start, 4), start.len())
    let none_yet = file.read(&mut start, 0) else err {
        print("max 0:", err)
        let all = try rest(file, start)
        print(str.from_utf8(&all))
        return
    }
    print("read", none_yet)
}

fn refused(path: &str) {
    let file = fs.open(path) else err {
        print(path, err)
        return
    }
    file.close()
    print("opened", path)
}

fn work() fails str {
    try words()
    print(try size("words.txt", 1), try size("words.txt", 1 << 40), try size("empty.txt", 9))
    print(try size("large.bin", 1 << 20), try size("large.bin", 1 << 40))
    let whole = try fs.read_bytes("large.bin")
    let text = try fs.read_file("large.bin")
    print(whole.len(), text.len())
}

fn main() {
    work() else err {
        print("failed:", err)
        return
    }
    refused("missing.txt")
    refused(".")
    // Each one is closed again, because only a few can be open.
    for i in 0..500 {
        let file = fs.open("words.txt") else err {
            print("at", i, err)
            return
        }
        if i == 499 { file.close() }
    }
    print("done")
}
"#;
    let want = "4 5\nmax 0: Invalid argument\n\">one two three\"\n13 13 0\n73400320 73400320\n73400320 73400320\n\
        missing.txt No such file or directory\n. Is a directory\ndone\n";
    runs_with_few_files(&dir, src, want);
    let _ = fs::remove_dir_all(&dir);
}

/// Runs a program in `dir`, where it can only have a few files open. Then it does so again with checks: nothing is read or
/// written outside its place, and each block has the size that it was made with.
fn runs_with_few_files(dir: &Path, src: &str, want: &str) {
    let run = |program: &Path| {
        let few = format!("ulimit -n 64; exec '{}'", program.display());
        let out = Command::new("sh").args(["-c", &few]).current_dir(dir).output().unwrap();
        let errors = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{}: {errors}", program.display());
        assert_eq!(String::from_utf8_lossy(&out.stdout), want);
    };
    run(&build_program(dir, src));

    fs::write(dir.join("app.c"), emit_c_output(dir, src)).unwrap();
    for flags in [
        &["-DKR_PLAIN_MALLOC", "-fsanitize=address,undefined", "-fno-sanitize-recover=all"][..],
        &["-DKR_CHECK_ALLOC_SIZE"],
    ] {
        let mut clang = Command::new("clang");
        clang.args(["-std=c11", "-fwrapv", "-fexceptions", "-Wall", "-Wextra", "-Werror", "-O1", "-g", "app.c", "-lm"]);
        let out = clang.args(["-o", "checked"]).args(flags).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        run(&dir.join("checked"));
    }
}

/// `fs.create`, `fs.open_append` and what an open file can do.
#[test]
fn std_fs_files_open_for_writing() {
    let dir = temp_dir("open_files");
    fs::write(dir.join("given.txt"), "one\ntwo\nhal").unwrap();
    let src = r#"
import "std/fs"
import { File } from "std/fs"
import "std/sync"

/// Reads all lines of a log, cuts off a last one without its line break, and keeps the file open.
struct Log {
    file: File
    lines: [str]

    fn open(path: &str) -> Log fails str {
        let mut file = try fs.open_append(path)
        let mut all: [u8] = []
        while (try file.read(&mut all, 5)) > 0 {}
        let mut lines: [str] = []
        let mut start = 0usize
        for i in 0..all.len() {
            if all[i] == 10 {
                lines.push(str.from_utf8(all[start..i]) else str("?"))
                start = i + 1
            }
        }
        if start < all.len() { try file.truncate(start) }
        return Log(file: file, lines: lines)
    }

    fn add(&mut self, line: str) fails str {
        try self.file.write_str(&f"{line}\n")
        self.lines.push(line)
    }
}

fn logs() fails str {
    let mut log = try Log.open("given.txt")
    print(log.lines)
    try log.add(str("three"))
    try log.file.sync()
    print(try fs.read_file("given.txt"))
    let mut again = try Log.open("given.txt")
    try again.add(str("four"))
    try log.add(str("five"))
    print((try Log.open("given.txt")).lines)
    let empty = try Log.open("new.txt")
    print(empty.lines, fs.exists("new.txt"))
}

fn places() fails str {
    let mut file = try fs.create("places.txt")
    try file.write_all(&[97, 98, 99, 100])
    try file.truncate(2)
    try file.write_str("é")
    file.close()
    print(try fs.read_file("places.txt"))

    let mut both = try fs.open_append("places.txt")
    let mut part: [u8] = []
    let first = try both.read(&mut part, 1)
    try both.write_str("end")
    let rest = try both.read(&mut part, 100)
    print("read", first, "write, read", rest, try fs.read_file("places.txt"))
    try both.truncate(0)
    print((try fs.read_file("places.txt")).len())
}

fn show(what: &str, fails_with: str?) { print(what, fails_with else str("no error")) }

fn write_to(file: &mut File) -> str? {
    file.write_str("x") else err { return err }
    return none
}

fn cut(file: &mut File) -> str? {
    file.truncate(0) else err { return err }
    return none
}

fn read_from(file: &mut File) -> str? {
    let mut part: [u8] = []
    let count = file.read(&mut part, 9) else err { return err }
    assert(count == part.len())
    return none
}

fn wrong_use() fails str {
    let mut reads = try fs.open("given.txt")
    show("write to one from open:", write_to(&mut reads))
    show("cut one from open:", cut(&mut reads))
    let mut writes = try fs.create("places.txt")
    show("read one from create:", read_from(&mut writes))
    try fs.chmod("places.txt", 0o200)
    let mut only = try fs.open_append("places.txt")
    show("write to one that nobody may read:", write_to(&mut only))
    let _ = fs.create("no/folder.txt") else err {
        print("create:", err)
        let _ = fs.open_append(".") else err {
            print("open_append:", err)
            return
        }
        return
    }
}

fn many() fails str {
    let shared = sync.mutex(try fs.create("many.txt"))
    let mut tasks: [sync.Task[void]] = []
    for who in 0..8 {
        let file = shared.share()
        tasks.push(sync.spawn(|| {
            for i in 0..50 {
                file.update(|file| {
                    file.write_str(&f"{who} {i}\n") else err {
                        print(err)
                        return
                    }
                })
            }
        }))
    }
    sync.wait_each(tasks)
    let text = try fs.read_file("many.txt")
    let mut next = [0, 0, 0, 0, 0, 0, 0, 0]
    for line in text.trim().split("\n") {
        let parts = line.split(" ")
        let who = parts[0].parse_int() else -1
        assert((parts[1].parse_int() else -1) == next[who])
        next[who] += 1
    }
    print(next)
    // Each one is closed again, because only a few can be open.
    for _ in 0..500 {
        let mut file = try fs.open_append("many.txt")
        try file.write_all(&[33])
    }
    print((try fs.read_file("many.txt")).len() - text.len())
}

/// Whoever read the pipe has gone. That must not end the program.
fn into_a_pipe() fails str {
    let waits = sync.spawn_os(|| try fs.open("pipe"))
    let mut pipe = try fs.open_append("pipe")
    let mut reader = try waits.wait()
    show("somebody reads the pipe:", write_to(&mut pipe))
    let mut part: [u8] = []
    print(try reader.read(&mut part, 9))
    reader.close()
    show("nobody reads the pipe:", write_to(&mut pipe))
    show("and again:", write_to(&mut pipe))
}

fn main() fails str {
    try logs()
    try places()
    try into_a_pipe()
    try wrong_use()
    try many()
    for name in ["places.txt", "new.txt", "many.txt"] { try fs.remove(name) }
    try fs.write_file("given.txt", "one\ntwo\nhal")
}
"#;
    let want = "[\"one\", \"two\"]\none\ntwo\nthree\n\n[\"one\", \"two\", \"three\", \"four\", \"five\"]\n[] true\n\
        abé\nread 1 write, read 0 abéend\n0\n\
        somebody reads the pipe: no error\n1\nnobody reads the pipe: Broken pipe\nand again: Broken pipe\n\
        write to one from open: The file is only open for reading\ncut one from open: The file is only open for reading\n\
        read one from create: The file is only open for writing\nwrite to one that nobody may read: no error\n\
        create: No such file or directory\nopen_append: Is a directory\n\
        [50, 50, 50, 50, 50, 50, 50, 50]\n500\n";
    let made = Command::new("mkfifo").arg(dir.join("pipe")).status().expect("mkfifo");
    assert!(made.success());
    runs_with_few_files(&dir, src, want);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn std_os_environment_folder_machine_and_whole_input() {
    let dir = temp_dir("os_more");
    let app = build_program(
        &dir,
        r#"
import "std/os"

fn about() fails str {
    for v in &(try os.env_all()) { print(f"{v.name}={v.value}") }
    print(try os.cwd())
    try os.chdir("sub")
    print(try os.cwd())
    print(os.pid())
    print(os.cpu_count() >= 1, !(try os.hostname()).is_empty())
    try os.chdir("missing")
}

fn input(what: &str) fails str {
    if what == "text" { print((try os.read_stdin()).len()) }
    if what == "text5" { print(try os.read_stdin_max(5)) }
    if what == "bytes" { print((try os.read_stdin_bytes()).len()) }
    if what == "bytes5" { print(try os.read_stdin_bytes_max(5)) }
    if what == "line" {
        print((try os.read_line()) else str("nothing"))
        print(try os.read_stdin())
    }
}

fn main() {
    let args = os.args()
    if args.len() == 1 {
        about() else err { print("failed:", err); return }
        return
    }
    input(&args[1]) else err { print("failed:", err); return }
}
"#,
    );

    fs::create_dir(dir.join("sub")).unwrap();
    let start = |arg: Option<&str>| {
        let mut app = Command::new(&app);
        app.args(arg)
            .current_dir(&dir)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        app
    };
    let child = start(None)
        .env("B", "x=y")
        .env("A_LONG", "")
        .env("A", "\u{e9}")
        .spawn()
        .unwrap();
    let pid = child.id().to_string();
    let out = String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap();
    // macOS adds a variable to every program.
    let lines: Vec<&str> = out
        .lines()
        .filter(|line| !line.starts_with("__CF"))
        .collect();
    let real = fs::canonicalize(&dir).unwrap();
    let (here, sub) = (
        real.display().to_string(),
        real.join("sub").display().to_string(),
    );
    let missing = "failed: No such file or directory";
    assert_eq!(
        lines,
        [
            "A=\u{e9}",
            "A_LONG=",
            "B=x=y",
            &here,
            &sub,
            &pid,
            "true true",
            missing
        ]
    );

    let give = |arg: &str, input: &[u8]| {
        let mut child = start(Some(arg)).spawn().unwrap();
        // The program can stop reading before the end, so this can fail.
        let _ = child.stdin.take().unwrap().write_all(input);
        String::from_utf8(child.wait_with_output().unwrap().stdout).unwrap()
    };
    let mut seen = Vec::new();
    for (arg, input) in [
        ("text", &b""[..]),
        ("text", &b"0123456789".repeat(100_000)),
        ("text", b"a\xff"),
        ("text", &vec![b'x'; (16 << 20) + 1]),
        ("text5", b"12345"),
        ("text5", b"123456"),
        ("bytes", &[0xff; 70_000]),
        ("bytes5", &[0, 255, 7]),
        ("bytes5", b"123456"),
        ("line", b"first\nsecond\nthird"),
    ] {
        seen.push(format!("{arg}: {}", give(arg, input).trim_end()));
    }
    assert_eq!(
        seen,
        [
            "text: 0",
            "text: 1000000",
            "text: failed: Not valid UTF-8 text",
            "text: failed: Larger than allowed",
            "text5: 12345",
            "text5: failed: Larger than allowed",
            "bytes: 70000",
            "bytes5: [0, 255, 7]",
            "bytes5: failed: Larger than allowed",
            "line: first\nsecond\nthird",
        ]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn std_fs_metadata_copies_links_and_removing_folders() {
    let dir = temp_dir("fs_more");
    // Everything it deletes is in this folder. `scripts/runtime/os_test.c` tests which paths are refused.
    let app = build_program(
        &dir,
        r#"
import "std/fs"
import { FileInfo, FileKind } from "std/fs"

fn kind(info: &FileInfo) -> &str {
    return when info.kind {
        File { "file" }
        Dir { "dir" }
        Symlink { "symlink" }
        Other { "other" }
    }
}

fn show(name: &str, info: &FileInfo) {
    print(name, kind(info), info.size, info.mode, info.is_symlink)
}

fn work() fails str {
    try fs.mkdir("made")
    try fs.write_file("made/a.txt", "hello")
    try fs.chmod("made/a.txt", 0o750)
    try fs.copy_file("made/a.txt", "made/b.txt")
    print(try fs.read_file("made/b.txt"))
    try fs.write_file("made/c.txt", "something longer")
    try fs.copy_file("made/a.txt", "made/c.txt")
    print(try fs.read_file("made/c.txt"))

    try fs.symlink("a.txt", "made/link")
    try fs.symlink("nowhere", "made/broken")
    refused()
    print(try fs.read_file("made/a.txt"))
    print(try fs.read_link("made/link"), try fs.read_link("made/broken"))

    show("a", &(try fs.metadata("made/a.txt")))
    show("b", &(try fs.metadata("made/b.txt")))
    show("link", &(try fs.metadata("made/link")))
    let link = try fs.symlink_metadata("made/link")
    print(kind(&link), link.size, link.is_symlink)
    print(kind(&(try fs.metadata("made"))), kind(&(try fs.metadata("/dev/null"))))
    print((try fs.metadata("old")).modified_ms)

    try fs.remove_all("made/link")
    print(fs.exists("made/a.txt"))
    try fs.symlink("../keep", "made/keep")
    try fs.mkdir_all("made/x/y/z")
    try fs.remove_all("made")
    print(fs.exists("made"), fs.exists("keep/file"))
    try fs.remove_all("made")
}

fn refused() {
    for step in 0..9 {
        if step == 0 { fs.mkdir("made") else err { print("mkdir:", err); continue } }
        if step == 1 { fs.mkdir("no/made") else err { print("mkdir:", err); continue } }
        if step == 2 { fs.chmod("made/a.txt", 0o10000) else err { print("chmod:", err); continue } }
        if step == 3 { fs.copy_file("made", "made/d") else err { print("copy:", err); continue } }
        if step == 4 { fs.copy_file("made/a.txt", "made/link") else err { print("copy:", err); continue } }
        if step == 5 { let _ = fs.read_link("made/a.txt") else err { print("read_link:", err); continue } }
        if step == 6 { let _ = fs.metadata("made/broken") else err { print("metadata:", err); continue } }
        if step == 7 { fs.symlink("a.txt", "made/link") else err { print("symlink:", err); continue } }
        if step == 8 { fs.remove_all("keep/.") else err { print("remove_all:", err); continue } }
        print("not refused:", step)
    }
}

fn main() {
    work() else err { print("failed:", err); return }
}
"#,
    );

    let work = dir.join("work");
    fs::create_dir_all(work.join("keep")).unwrap();
    fs::write(work.join("keep/file"), "").unwrap();
    let old = fs::File::create(work.join("old")).unwrap();
    old.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_234_567_890_123))
        .unwrap();
    let out = Command::new(&app).current_dir(&work).output().unwrap();
    let out = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            "hello",
            "hello",
            "mkdir: File exists",
            "mkdir: No such file or directory",
            "chmod: Invalid argument",
            "copy: Is a directory",
            "copy: Both names are the same file",
            "read_link: Invalid argument",
            "metadata: No such file or directory",
            "symlink: File exists",
            "remove_all: Invalid argument",
            "hello",
            "a.txt nowhere",
            "a file 5 488 false",
            "b file 5 488 false",
            "link file 5 488 true",
            "symlink 5 true",
            "dir other",
            "1234567890123",
            "true",
            "false true",
            "failed: No such file or directory",
        ]
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn std_exec_stdout_stderr_input_dir_and_timeout() {
    let dir = temp_dir("exec");
    let bin = build_program(
        &dir,
        r#"
import "std/exec"
import "std/fs"

fn main() {
    // 1. Simple command via /bin/echo
    let r1 = exec.run("/bin/echo", &[str("hello"), str("kraken")], 5000) else err {
        print("r1 err:", err)
        return
    }
    print(r1.code, r1.timed_out, r1.cut, r1.stdout.trim(), r1.stderr.len())

    // 2. Capture both stdout, stderr, and non-zero exit code
    let r2 = exec.run(
        "/bin/sh",
        &[str("-c"), str("echo out-msg; echo err-msg >&2; exit 7")],
        5000,
    ) else err {
        print("r2 err:", err)
        return
    }
    print(r2.code, r2.stdout.trim(), r2.stderr.trim())

    // 3. run_with_input feeding stdin and running in a temp directory
    let work = fs.make_temp_dir() else err { print(err); return }
    let r3 = exec.run_with_input(
        "/bin/sh",
        &[str("-c"), str("cat; pwd")],
        "piped-in\n",
        &work,
        5000,
    ) else err {
        print("r3 err:", err)
        return
    }
    let work_real = fs.real_path(&work) else err { print(err); return }
    print(r3.code, r3.stdout.starts_with("piped-in\n"), r3.stdout.trim().ends_with(&work_real))
    fs.remove(&work) else err { print(err); return }

    // 4. Timeout kills slow child process cleanly
    let r4 = exec.run("/bin/sleep", &[str("5")], 60) else err {
        print("r4 err:", err)
        return
    }
    print(r4.timed_out, r4.code)

    // 5. Missing program fails via `else err`
    let _ = exec.run("/nonexistent/kraken-no-such-binary-xyz", &[], 1000) else err {
        print("missing-exec:", !err.is_empty())
        return
    }
    print("unexpected exec success")
}
"#,
    );
    let out = Command::new(&bin).output().expect("run exec binary");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        out.status.success(),
        "exec binary failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "0 false false hello kraken 0\n",
            "7 out-msg err-msg\n",
            "0 true true\n",
            "true -1\n",
            "missing-exec: true\n",
        )
    );
}

#[test]
fn unused_runtime_std_headers_are_not_emitted() {
    let dir = temp_dir("headers");

    let plain_c = emit_c_output(&dir, "fn main() { print(\"hello\") }\n");
    for guard in [
        "KR_STD_TEXT",
        "KR_STD_SYS",
        "KR_STD_CLOCK",
        "KR_STD_OS",
        "KR_STD_FS",
        "KR_STD_EXEC",
    ] {
        assert!(
            !plain_c.contains(guard),
            "plain program unexpectedly emitted {guard}"
        );
    }
    assert!(plain_c.contains("int main(void)"));
    assert!(!plain_c.contains("kr_os_start"));

    // Program using only std/clock gets ONLY KR_STD_CLOCK (no sys/os/fs/exec/text).
    let clock_c = emit_c_output(
        &dir,
        "import \"std/clock\"\nfn main() { print(clock.now_ms()) }\n",
    );
    assert!(clock_c.contains("KR_STD_CLOCK"));
    for guard in [
        "KR_STD_TEXT",
        "KR_STD_SYS",
        "KR_STD_OS",
        "KR_STD_FS",
        "KR_STD_EXEC",
    ] {
        assert!(
            !clock_c.contains(guard),
            "clock-only program unexpectedly emitted {guard}"
        );
    }
    assert!(clock_c.contains("int main(void)"));

    // Program using std/os gets kr_os_start(argc, argv) and no fs/clock/exec.
    let os_c = emit_c_output(
        &dir,
        "import \"std/os\"\nfn main() { print(os.args().len()) }\n",
    );
    assert!(os_c.contains("KR_STD_OS"));
    assert!(os_c.contains("kr_os_start(argc, argv)"));
    for guard in ["KR_STD_CLOCK", "KR_STD_FS", "KR_STD_EXEC"] {
        assert!(
            !os_c.contains(guard),
            "os-only program unexpectedly emitted {guard}"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn runtime_std_modules_pass_lint_cleanly() {
    let dir = temp_dir("lint");
    let file = dir.join("main.kr");
    fs::write(
        &file,
        r#"import "std/os"
import "std/clock"
import "std/fs"
import "std/exec"

fn main() {
    let argv = os.args()
    let now = clock.now_ms()
    let exists = fs.exists(".")
    let out = exec.run("/bin/echo", &[str("hi")], 1000) else err {
        os.eprint(&err)
        return
    }
    print(argv.len(), now > 0, exists, out.code)
}
"#,
    )
    .expect("write lint main.kr");
    let lint = Command::new(kraken_bin())
        .arg("lint")
        .arg(&file)
        .output()
        .expect("invoke kraken lint");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        lint.status.success(),
        "kraken lint failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&lint.stdout),
        String::from_utf8_lossy(&lint.stderr)
    );
    assert!(
        String::from_utf8_lossy(&lint.stdout).contains("1 file checked, no problems"),
        "{}",
        String::from_utf8_lossy(&lint.stdout)
    );
}

/// The reader has 4,096 bytes on the stack, and on Linux, what finds out how much memory there is has 12 KB. They don't belong
/// into the functions of the program: clang doesn't put them into one that calls itself, but it did if two functions call each
/// other, as in a parser with files that name others. With `fs.read_file` they got 900 levels deep on Linux in Kraken 0.9.
#[test]
fn functions_that_read_files_can_call_each_other_very_deep() {
    for (import, read, levels) in [("", "read_file", "60000"), ("import \"std/fs\"\n", "fs.read_file", "20000")] {
        let dir = temp_dir("deep");
        fs::write(dir.join("small.txt"), "x").unwrap();
        let code = format!(
            "import \"std/os\"\n{import}
fn of_file(level: int, n: &mut int) -> int {{
    let text = {read}(\"small.txt\") else \"\"
    *n += text.len() as int
    if level % 2 == 0 {{ return of_part(level, n) + 1 }}
    return of_list(level, n) + of_part(0, n)
}}

fn of_part(level: int, n: &mut int) -> int {{
    if level <= 0 {{ return 0 }}
    if level % 3 == 0 {{ return of_list(level - 1, n) + 1 }}
    return of_file(level - 1, n) + 1
}}

fn of_list(level: int, n: &mut int) -> int {{
    if level <= 0 {{ return 0 }}
    if level % 5 == 0 {{ return of_part(level - 1, n) + 2 }}
    return of_file(level - 1, n) + 2
}}

fn main() {{
    let mut n = 0
    let sum = of_file(os.args()[1].parse_int() else 0, &mut n)
    print(sum > 0, n > 0)
}}
"
        );
        fs::write(dir.join("main.kr"), code).unwrap();
        let built = Command::new(kraken_bin()).args(["build", "--release", "main.kr", "-o", "app"]).current_dir(&dir).output().unwrap();
        assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
        let ran = Command::new(dir.join("app")).arg(levels).current_dir(&dir).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "true true\n", "{read}: {}", String::from_utf8_lossy(&ran.stderr));
        let _ = fs::remove_dir_all(&dir);
    }
}
