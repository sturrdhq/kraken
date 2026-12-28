//! A line goes out in one piece, with its end, also if many tasks print at the same time.

use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixDatagram, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::time::Duration;

/// A folder that is removed when the test ends.
struct Folder(PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PROGRAM: &str = r#"import "std/os"
import "std/sync"

struct Plain { n: int, name: str }

struct Quiet { n: int }

impl Debug for Quiet {
    fn string(&self) -> str { return f"quiet {self.n}" }
}

struct Loud { n: int }

impl Debug for Loud {
    fn string(&self) -> str {
        print("inside")
        return f"loud {self.n}"
    }
}

struct Slow { n: int }

impl Debug for Slow {
    fn string(&self) -> str {
        sync.yield_now()
        return f"slow {self.n}"
    }
}

struct Weak { n: int }

impl Debug for Weak {
    fn string(&self) -> str { return f"weak {[7, 8][self.n]}" }
}

fn many(text: &str, count: int) -> str {
    let mut all = str("")
    for _ in 0..count { all.push_str(text) }
    return all
}

fn said(k: int) -> int {
    print("said", k)
    return k
}

fn values(k: int) {
    let long = many("x", 700)
    for i in 0..20 {
        print(12345)
        print("task", k, true, 0.5, 'c', i)
        print(f"task {k} text {i}")
        print(Plain(n: k, name: str("name")))
        print("value", said(k), f"and {said(k)}")
        print(long)
        print()
    }
}

/// Lines that are much longer than what is written at once.
fn long(k: int) {
    let mut plain: [Plain] = []
    let mut quiet: [Quiet] = []
    for _ in 0..2000 {
        plain.push(Plain(n: k, name: str("name")))
        quiet.push(Quiet(n: k))
    }
    for _ in 0..5 {
        print(plain)
        print("two", quiet)
    }
}

fn loud(k: int) {
    let mut all: [Loud] = []
    for _ in 0..1000 { all.push(Loud(n: k)) }
    print(all)
}

fn slow(k: int) {
    let mut all: [Slow] = []
    for _ in 0..1000 { all.push(Slow(n: k)) }
    print(all)
}

/// Shows itself with a `print`, which crashes too.
struct Talks { all: [Weak] }

impl Debug for Talks {
    fn string(&self) -> str {
        print("inside", self.all)
        return str("never")
    }
}

/// `count` of them, and only the last one crashes.
fn weak_ones(count: int) -> [Weak] {
    let mut all: [Weak] = []
    for i in 0..count { all.push(Weak(n: i == count - 1 ? 2 : 0)) }
    return all
}

fn weak(k: int) {
    let all = weak_ones([3, 2000, 9000, 20000][k % 4])
    let _ = sync.catch_panic(|| { print("weak", k, all, "end") })
    print("after", k)
    let talks = Talks(all: weak_ones(3))
    let _ = sync.catch_panic(|| { print("outside", k, talks, "end") })
    print("after", k)
}

/// Lines of all sizes. Each one has to be one write. With `only`, just the lines of this round.
fn sizes(only: int?) {
    let mut plain: [Plain] = []
    for i in 0..100 {
        let text = many("line\n", i * i)
        plain.push(Plain(n: i, name: text.copy()))
        if (only else i) != i { continue }
        print(i, text, "end")
        print(f"{text}{i}")
        if i < 40 { print(plain, i) }
        print(text, text, i, text, 0.5, text, text, true, text)
    }
}

/// How many lines can't be written.
fn caught(k: int) -> int {
    let long = many("x", 5000)
    let quiet = [Quiet(n: k), Quiet(n: k)]
    let mut failed = 0
    for i in 0..100 {
        if !sync.catch_panic(|| { print("line", k, long, i) }) { failed += 1 }
        if !sync.catch_panic(|| { print("list", quiet, long, i) }) { failed += 1 }
    }
    return failed
}

fn full() {
    let mut all: [sync.Task[int]] = []
    for k in 0..8 { all.push(sync.spawn(|| caught(k))) }
    let mut failed = 0
    for one in sync.wait_each(all) { failed += one }
    os.eprint(f"{failed} failed")
}

fn errors(k: int) {
    let line = many(f"{k % 10}", 200000)
    for _ in 0..5 { os.eprint(&line) }
}

fn main() {
    let args = os.args()
    if args[1] == "sizes" {
        sizes(args.len() > 2 ? args[2].parse_int() : none)
        return
    }
    if args[1] == "full" {
        full()
        return
    }
    if args[1] == "crash" {
        print("before")
        print("weak", 0, weak_ones(args[2].parse_int() else 1), "end")
    }
    let work = when str(args[1]) {
        "values" { values }
        "long" { long }
        "loud" { loud }
        "slow" { slow }
        "weak" { weak }
        _ { errors }
    }
    let tasks = args[2].parse_int() else 1
    let mut all: [sync.Task[void]] = []
    for k in 0..tasks { all.push(sync.spawn(|| work(k))) }
    sync.wait_each(all)
}
"#;

/// So many functions that the program is compiled in parts.
fn many_functions() -> String {
    (0..80).map(|i| format!("\nfn number{i}() {{ print({i}, \"of\", 80) }}\n")).collect()
}

/// `code` is how the program has to end: with 0, or with 1 if a task crashes.
fn run(program: &Path, what: &str, tasks: usize, code: i32) -> Output {
    let out = Command::new(program).args([what, &tasks.to_string()]).output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{what}: {}", String::from_utf8_lossy(&out.stderr));
    out
}

/// The lines of `text`, sorted, and each only once with how often it is there.
fn counted(text: &[u8]) -> Vec<(usize, String)> {
    let text = std::str::from_utf8(text).unwrap();
    assert!(text.ends_with('\n'), "the last line has no end");
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort_unstable();
    lines.chunk_by(|a, b| a == b).map(|same| (same.len(), same[0].to_string())).collect()
}

fn list(count: usize, item: &str) -> String {
    format!("[{}]", vec![item; count].join(", "))
}

/// Compares what tasks print with `expected`, in any order. A wrong line is shown without most of its text.
fn check(way: &str, program: &Path, what: &str, tasks: usize, expected: impl Fn(usize) -> Vec<(usize, String)>) {
    let mut wanted: std::collections::BTreeMap<String, usize> = Default::default();
    for (count, line) in (0..tasks).flat_map(expected) {
        *wanted.entry(line).or_default() += count;
    }
    let found = counted(&run(program, what, tasks, 0).stdout);
    for (count, line) in &found {
        let start: String = line.chars().take(200).collect();
        assert_eq!(wanted.remove(line), Some(*count), "{way}, {what}: {} characters, {start}", line.len());
    }
    assert!(wanted.is_empty(), "{way}, {what}: {} different lines are missing", wanted.len());
}

/// What `sizes` prints in each round.
fn sizes() -> Vec<Vec<String>> {
    let mut plain: Vec<String> = Vec::new();
    let round = |i: usize| {
        let text = "line\n".repeat(i * i);
        let mut lines = vec![format!("{i} {text} end\n"), format!("{text}{i}\n")];
        plain.push(format!("Plain(n: {i}, name: \"{}\")", text.replace('\n', "\\n")));
        if i < 40 {
            lines.push(format!("[{}] {i}\n", plain.join(", ")));
        }
        lines.push(format!("{text} {text} {i} {text} 0.5 {text} {text} true {text}\n"));
        lines
    };
    (0..100).map(round).collect()
}

/// A socket keeps the writes apart. On macOS it only takes such large ones after this.
fn has_room(socket: &UnixDatagram) {
    use std::os::fd::AsRawFd;
    unsafe extern "C" {
        fn setsockopt(fd: i32, level: i32, name: i32, value: *const i32, len: u32) -> i32;
    }
    let (level, names) = if cfg!(target_os = "macos") { (0xffff, [0x1001, 0x1002]) } else { (1, [7, 8]) };
    for name in names {
        // SAFETY: the system only reads the number, and only during the call.
        assert_eq!(unsafe { setsockopt(socket.as_raw_fd(), level, name, &(1 << 20), 4) }, 0);
    }
}

/// One run for each round, because its lines have to fit into the socket: macOS gives an error if it is full.
fn check_writes(way: &str, program: &Path) {
    for (round, lines) in sizes().iter().enumerate() {
        check_round(way, program, round, lines);
    }
}

fn check_round(way: &str, program: &Path, round: usize, lines: &[String]) {
    let (ours, theirs) = UnixDatagram::pair().unwrap();
    for end in [&ours, &theirs] {
        has_room(end);
    }
    let output = Stdio::from(OwnedFd::from(theirs));
    let mut child = Command::new(program).args(["sizes", &round.to_string()]).stdout(output).spawn().unwrap();
    ours.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    let mut buffer = vec![0; 1 << 20];
    for line in lines {
        let (mut read, mut writes) = (Vec::new(), 0);
        while read.len() < line.len() {
            let n = ours.recv(&mut buffer).unwrap();
            read.extend_from_slice(&buffer[..n]);
            writes += 1;
        }
        assert!(read == line.as_bytes(), "{way}: a line of {} bytes is wrong", line.len());
        assert!(writes == 1 || line.len() > 65536, "{way}: {writes} writes for {} bytes", line.len());
    }
    assert!(child.wait().unwrap().success(), "{way}");
}

/// The reader is slow, and the output never waits for it.
fn check_slow_reader(way: &str, program: &Path) {
    let (mut ours, theirs) = UnixStream::pair().unwrap();
    theirs.set_nonblocking(true).unwrap();
    let output = Stdio::from(OwnedFd::from(theirs));
    let mut child = Command::new(program).arg("sizes").stdout(output).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(50));
    let mut read = Vec::new();
    ours.read_to_end(&mut read).unwrap();
    assert!(child.wait().unwrap().success(), "{way}");
    let wanted = sizes().concat().concat();
    assert!(read == wanted.as_bytes(), "{way}: {} of {} bytes", read.len(), wanted.len());
}

/// A file with a limit, as a disk that is full. Each `print` that doesn't fit crashes, and the others can go on.
fn check_full(way: &str, program: &Path, file: &Path) {
    let shell = format!("trap '' XFSZ; ulimit -f 1000; exec '{}' full >'{}'", program.display(), file.display());
    let out = Command::new("sh").args(["-c", &shell]).output().unwrap();
    let errors = String::from_utf8_lossy(&out.stderr);
    let printed = std::fs::read(file).unwrap().iter().filter(|c| **c == b'\n').count();
    let failed = 1600 - printed;
    assert!((50..250).contains(&printed), "{way}: {printed} lines");
    assert!(errors.contains(&format!("{failed} failed\n")), "{way}: {printed} lines, {errors:.500}");
    let message = "kraken panic: can't write the output: File too large\n";
    assert_eq!(errors.matches(message).count(), failed, "{way}");
}

fn check_all(way: &str, more: &str, options: &[&str]) {
    let folder = Folder(std::env::temp_dir().join(format!("kraken_print_{way}_{}", std::process::id())));
    std::fs::create_dir_all(&folder.0).unwrap();
    let (file, program) = (folder.0.join("main.kr"), folder.0.join("program"));
    std::fs::write(&file, format!("{PROGRAM}{more}")).unwrap();
    let mut build = Command::new(env!("CARGO_BIN_EXE_kraken"));
    let built = build.arg("build").args(options).arg(&file).arg("-o").arg(&program).output().unwrap();
    assert!(built.status.success(), "{way}: {}", String::from_utf8_lossy(&built.stderr));

    check(way, &program, "values", 100, |k| {
        let mut all = vec![
            (20, "12345".to_string()),
            (20, format!("Plain(n: {k}, name: \"name\")")),
            (40, format!("said {k}")),
            (20, format!("value {k} and {k}")),
            (20, "x".repeat(700)),
            (20, String::new()),
        ];
        all.extend((0..20).map(|i| (1, format!("task {k} true 0.5 c {i}"))));
        all.extend((0..20).map(|i| (1, format!("task {k} text {i}"))));
        all
    });
    check(way, &program, "long", 20, |k| {
        let plain = list(2000, &format!("Plain(n: {k}, name: \"name\")"));
        vec![(5, plain), (5, format!("two {}", list(2000, &format!("quiet {k}"))))]
    });
    // A function that prints or waits while its value is shown neither gets into the line nor stops the others.
    check(way, &program, "loud", 20, |k| vec![(1000, "inside".to_string()), (1, list(1000, &format!("loud {k}")))]);
    check(way, &program, "slow", 20, |k| vec![(1, list(1000, &format!("slow {k}")))]);

    // A crash in the middle of a line: all that came before is there, and what comes next is on a line of its own.
    let cut = |count: usize| format!("[{}", "weak 7, ".repeat(count - 1));
    let out = run(&program, "weak", 20, 1);
    assert_eq!(String::from_utf8_lossy(&out.stderr).matches("kraken panic: list index").count(), 40, "{way}");
    let mut wanted = vec![(20, format!("inside {}", cut(3)))];
    for k in 0..20 {
        wanted.push((1, format!("weak {k} {}", cut([3, 2000, 9000, 20000][k % 4]))));
        wanted.extend([(2, format!("after {k}")), (1, format!("outside {k} "))]);
    }
    wanted.sort_by(|a, b| a.1.cmp(&b.1));
    let found = counted(&out.stdout);
    let different = found.iter().filter(|line| !wanted.contains(line)).map(|(count, line)| (count, line.len()));
    assert!(found == wanted, "{way}, weak: {:?}", different.collect::<Vec<_>>());
    for count in [3, 20000] {
        let out = Command::new(&program).args(["crash", &count.to_string()]).output().unwrap();
        assert!(
            out.stdout == format!("before\nweak 0 {}\n", cut(count)).as_bytes(),
            "{way}, crash: {} bytes",
            out.stdout.len()
        );
    }

    check_writes(way, &program);
    check_slow_reader(way, &program);
    check_full(way, &program, &folder.0.join("full.txt"));

    let found = counted(&run(&program, "errors", 20, 0).stderr);
    let wanted: Vec<_> = (0..10).map(|k| (10, k.to_string().repeat(200_000))).collect();
    assert!(found == wanted, "{way}, eprint: {} different lines", found.len());
}

#[test]
fn lines_of_many_tasks_are_whole_in_release() {
    check_all("release", "", &["--release"]);
}

#[test]
fn lines_of_many_tasks_are_whole_in_debug() {
    check_all("debug", "", &["--debug"]);
}

#[test]
fn lines_of_many_tasks_are_whole_in_a_program_in_parts() {
    check_all("parts", &many_functions(), &["--release"]);
}
