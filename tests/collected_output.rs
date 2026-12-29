//! What `os.output()` collects comes out whole, once and in the right order, however the program ends. And if it can't come
//! out, that isn't silent.
#![cfg(unix)]

mod common;

use std::io::{BufRead, BufReader, ErrorKind, PipeWriter, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;

use common::Source;

const PROGRAM: &str = r#"import "std/os"
import "std/sync"

extern "C" from "stdio.h" {
    fn putchar(c: i32) -> i32
}

fn lines(out: &mut os.Writer, from: int, to: int) {
    for i in from..to { out.write_str(f"line {i}\n") }
}

fn given() -> os.Writer {
    let mut out = os.output()
    lines(&mut out, 0, 2)
    return out
}

fn too_late() fails str {
    let mut out = os.output()
    lines(&mut out, 0, 3)
    fail str("late")
}

fn crash(xs: &[int]) -> int { return xs[xs.len()] }

struct Weak { n: int }

impl Debug for Weak {
    fn string(&self) -> str { return f"weak {[7, 8][self.n]}" }
}

fn deep(n: int, seen: &[int]) -> int {
    let mine = [n, seen[0] + n]
    return deep(n + 1, &mine) + mine[1]
}

fn collect_forever(task: int) {
    let mut out = os.output()
    let mut i = 0
    while true {
        out.write_str(f"task {task} line {i} end\n")
        i += 1
    }
}

fn sizes() {
    let mut out = os.output()
    let mut before = 0
    for size in [0, 1, 8190, 8191, 8192, 8193, 65534, 65535, 65536, 65537, 200000, 7, 0] {
        let mut part: [u8] = []
        for i in 0..size { part.push((i % 251) as u8) }
        out.write_all(&part)
        out.write_str(f"<{before}>\n")
        before = size
    }
}

fn main() fails str {
    let args = os.args()
    let n = args.len() > 2 ? args[2].parse_int() else 0 : 0
    let how = str(&args[1])
    if how == "tasks" || how == "exit-race" || how == "panic-race" {
        for task in 0..8 {
            if how != "tasks" {
                sync.spawn(|| { collect_forever(task) })
                continue
            }
            sync.spawn(|| {
                let mut out = os.output()
                for i in 0..n {
                    out.write_str(f"task {task} line {i} end\n")
                    if i % 1000 == 0 { sync.yield_now() }
                }
            })
        }
        if how == "tasks" {
            let _ = sync.wait_all(60000)
            return
        }
        sync.sleep_ms(n)
        if how == "exit-race" { os.exit(3) }
        print(crash(&[1]))
    }
    if how == "sizes" { sizes() }
    if how == "given" {
        let mut out = given()
        lines(&mut out, 2, 3)
    }
    if how == "fails" { try too_late() }
    let mut out = os.output()
    if how == "end" { lines(&mut out, 0, 3) }
    if how == "many" { lines(&mut out, 0, n) }
    if how == "exit" {
        lines(&mut out, 0, 3)
        os.exit(n)
    }
    if how == "panic" {
        lines(&mut out, 0, 3)
        print(crash(&[1]))
    }
    if how == "full-stack" {
        lines(&mut out, 0, 3)
        print(deep(1, &[1, 2]))
    }
    if how == "caught" {
        let _ = sync.catch_panic(|| {
            let mut own = os.output()
            lines(&mut own, 0, 3)
            print(crash(&[1]))
        })
    }
    if how == "main-first" {
        sync.spawn(|| {
            let mut own = os.output()
            lines(&mut own, 0, 3)
            sync.sleep_ms(20000)
        })
        sync.sleep_ms(200)
    }
    if how == "handed-on" {
        for i in 0..n {
            let mut own = os.output()
            own.write_str(f"head {i}\n")
            sync.spawn(|| {
                for k in 0..20 { own.write_str(f"row {i} {k}\n") }
            })
            print("started", i)
        }
        let _ = sync.wait_all(60000)
    }
    if how == "one-given" {
        for i in 0..n {
            let mut given = os.output()
            given.write_str(f"given {i}\n")
            let mut own = os.output()
            own.write_str(f"own {i}\n")
            sync.spawn(|| {
                for k in 0..30 { given.write_str(f"row {i} {k}\n") }
            })
            print("printed", i)
        }
        let _ = sync.wait_all(60000)
    }
    if how == "joined" {
        for task in 0..8 {
            sync.spawn(|| {
                let mut own = os.output()
                let mut errors = os.errors()
                for i in 0..n {
                    own.write_str(f"task {task} ")
                    print("line", i, "end")
                    errors.write_str(f"task {task} ")
                    os.eprint(f"line {i} end")
                }
            })
        }
        let _ = sync.wait_all(60000)
    }
    if how == "cut" {
        for task in 0..8 {
            sync.spawn(|| {
                for _ in 0..n {
                    let _ = sync.catch_panic(|| {
                        let mut own = os.output()
                        own.write_str(f"before {task}\ntask {task} ")
                        print("is cut", [Weak(n: 0), Weak(n: 2)], "never")
                    })
                    // The first value crashes, so the print itself has nothing yet.
                    let _ = sync.catch_panic(|| {
                        let mut own = os.output()
                        own.write_str(f"half {task} ")
                        print(Weak(n: 2))
                    })
                    let _ = sync.catch_panic(|| {
                        let mut own = os.output()
                        own.write_str(f"whole {task}\n")
                        print(Weak(n: 2))
                    })
                    print("after", task)
                }
            })
        }
        let _ = sync.wait_all(60000)
    }
    if how == "cut-once" {
        out.write_str("whole\nhalf ")
        print(Weak(n: 2))
    }
    if how == "stuck-error" {
        sync.spawn(|| {
            for _ in 0..n {
                let _ = sync.catch_panic(|| {
                    let mut own = os.output()
                    own.write_str("half ")
                    print("cut", Weak(n: 2))
                })
            }
        })
        sync.sleep_ms(300)
        for i in 0..20 { print("line", i) }
        let _ = sync.wait_all(60000)
    }
    if how == "stuck" {
        sync.spawn(|| {
            let mut own = os.output()
            lines(&mut own, 0, n)
        })
        sync.sleep_ms(200)
        for i in 0..20 { os.eprint(f"message {i}") }
        let _ = sync.wait_all(60000)
    }
    if how == "between" {
        out.write_str("a")
        print("b")
        out.write_str("c")
        os.eprint("on the other output")
        out.write_str("d\n")
        os.flush()
        out.write_all("no end".bytes())
    }
    if how == "with-c" {
        // The C library keeps these letters until somebody asks for them.
        let _ = putchar(97)
        out.write_str("b\n")
        try out.flush()
        let _ = putchar(99)
        out.write_str("d ")
        print("e")
        let _ = putchar(102)
        out.write_str("g\n")
    }
    if how == "heard" {
        lines(&mut out, 0, n)
        out.flush() else err {
            os.eprint(f"heard: {err}")
            return
        }
    }
}
"#;

/// The same program twice: with one C file, and with so many functions that `kraken build` makes several of it. Then `print`
/// and the writer are in different ones.
fn built(large: bool) -> &'static PathBuf {
    static BUILT: [OnceLock<(Source, PathBuf)>; 2] = [const { OnceLock::new() }; 2];
    let (_, program) = BUILT[usize::from(large)].get_or_init(|| {
        let mut code = PROGRAM.to_string();
        if large {
            for i in 0..80 {
                code += &format!("\nfn more_{i}(xs: &mut [int]) {{\n    for k in 0..xs.len() {{ xs[k] += {i} }}\n    xs.push({i})\n}}\n");
            }
            let calls: String = (0..80).map(|i| format!("    more_{i}(&mut xs)\n")).collect();
            code += &format!("\nfn all_of_them() -> usize {{\n    let mut xs = [1]\n{calls}    return xs.len()\n}}\n");
            let start = "    let how = str(&args[1])\n";
            code = code.replacen(start, &format!("{start}    if how == \"count\" {{ print(all_of_them()) }}\n"), 1);
        }
        let source = Source::new("collected_output", &code);
        let out = source.kraken(&["build", "--release", "-o", "program"]);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let program = source.0.join("program");
        (source, program)
    });
    program
}

fn both(check: impl Fn(&PathBuf)) {
    check(built(false));
    check(built(true));
}

fn run(program: &PathBuf, args: &[&str]) -> (Output, String, String) {
    let out = Command::new(program).args(args).output().expect("run the program");
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let (stdout, stderr) = (text(&out.stdout), text(&out.stderr));
    (out, stdout, stderr)
}

fn lines(count: usize) -> String {
    (0..count).map(|i| format!("line {i}\n")).collect()
}

#[test]
fn everything_comes_out_however_the_program_ends() {
    // The name, the exit code or none for a signal, and whether the lines have to be there exactly like this.
    let ways = [
        ("end", Some(0)),
        ("given", Some(0)),
        ("fails", Some(1)),
        ("exit", Some(0)),
        ("panic", None),
        ("full-stack", None),
        ("caught", Some(1)),
        ("main-first", Some(0)),
    ];
    both(|program| {
        for (how, code) in ways {
            let (out, stdout, stderr) = run(program, &[how, "0"]);
            assert_eq!((out.status.code(), stdout), (code, lines(3)), "{how}: {stderr}");
        }
        assert_eq!(run(program, &["exit", "7"]).0.status.code(), Some(7));
        assert_eq!(run(program, &["exit", "256"]).0.status.code(), Some(255));
    });
}

#[test]
fn a_print_comes_after_what_its_task_has_collected() {
    both(|program| {
        let (out, stdout, stderr) = run(program, &["between"]);
        assert_eq!((out.status.code(), stdout.as_str()), (Some(0), "ab\ncd\nno end"), "{stderr}");
        assert_eq!(stderr, "on the other output\n");
    });
}

/// `print` and what its task has collected are one piece, so the line of another task doesn't get between them.
#[test]
fn a_line_can_be_collected_and_printed() {
    both(|program| {
        let (out, stdout, stderr) = run(program, &["joined", "5000"]);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(lines_of_tasks(&stdout), [5000; 8]);
        assert_eq!(lines_of_tasks(&stderr), [5000; 8]);
    });
}

/// The same if a value crashes in the middle of it. The line ends there, and no other one gets into it.
#[test]
fn a_line_can_be_collected_and_cut_by_a_crash() {
    both(|program| {
        let (out, stdout, stderr) = run(program, &["cut", "100"]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(stderr.matches("kraken panic: ").count(), 2400);
        let mut found: Vec<_> = stdout.lines().collect();
        found.sort_unstable();
        let wanted = |task: usize| {
            let own = ["after {}", "before {}", "task {} is cut [weak 7, ", "half {} ", "whole {}"];
            own.map(|line| line.replace("{}", &task.to_string()))
        };
        let mut wanted: Vec<_> = (0..8).flat_map(wanted).flat_map(|line| std::iter::repeat_n(line, 100)).collect();
        wanted.sort_unstable();
        assert!(found == wanted, "{:?}", found.iter().find(|line| !wanted.iter().any(|w| w == *line)));
    });
}

/// While nobody reads the output, a task can still write messages, if it has collected nothing for the output itself.
#[test]
fn a_full_pipe_stops_no_message_of_another_task() {
    both(|program| {
        let mut command = Command::new(program);
        command.args(["stuck", "200000"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().expect("start the program");
        let (send, messages) = std::sync::mpsc::channel();
        let stderr = BufReader::new(child.stderr.take().expect("its messages"));
        let reader = thread::spawn(move || stderr.lines().map_while(Result::ok).for_each(|line| send.send(line).unwrap()));
        for i in 0..20 {
            let message = messages.recv_timeout(Duration::from_secs(20));
            if message.is_err() {
                child.kill().expect("stop the program");
            }
            assert_eq!(message, Ok(format!("message {i}")));
        }
        let mut stdout = String::new();
        child.stdout.take().expect("its output").read_to_string(&mut stdout).expect("read the output");
        assert!(stdout == lines(200_000));
        assert!(child.wait().expect("wait for the program").success());
        reader.join().expect("read all messages");
        assert_eq!(messages.recv().ok(), None);
    });
}

/// If both go to the same place, the whole lines come before the message, as with any other crash.
#[test]
fn whole_lines_come_before_the_message_of_a_crash() {
    both(|program| {
        let out = Command::new("sh").args(["-c", "exec \"$0\" cut-once 2>&1"]).arg(program).output().expect("run it in sh");
        let all = String::from_utf8(out.stdout).expect("text");
        assert!(all.starts_with("whole\nkraken panic: ") && all.ends_with("\nhalf \n"), "{all}");
    });
}

/// The same the other way round: nobody reads the messages, and the task that crashes has collected the start of a line.
#[test]
fn full_messages_stop_no_print_of_another_task() {
    both(|program| {
        let mut command = Command::new(program);
        command.args(["stuck-error", "2000"]).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().expect("start the program");
        let (send, lines) = std::sync::mpsc::channel();
        let stdout = BufReader::new(child.stdout.take().expect("its output"));
        let reader = thread::spawn(move || stdout.lines().map_while(Result::ok).for_each(|line| send.send(line).unwrap()));
        let mut cut = 0;
        for i in 0..20 {
            let line = loop {
                match lines.recv_timeout(Duration::from_secs(20)) {
                    Ok(line) if line == "half cut " => cut += 1,
                    other => break other,
                }
            };
            if line.is_err() {
                child.kill().expect("stop the program");
            }
            assert_eq!(line, Ok(format!("line {i}")));
        }
        assert!(cut < 2000, "the messages were never full");
        let mut stderr = String::new();
        child.stderr.take().expect("its messages").read_to_string(&mut stderr).expect("read the messages");
        assert_eq!(stderr.matches("kraken panic: ").count(), 2000);
        reader.join().expect("read the whole output");
        assert_eq!(cut + lines.iter().filter(|line| line == "half cut ").count(), 2000);
        assert_eq!(child.wait().expect("wait for the program").code(), Some(1));
    });
}

#[test]
fn what_c_code_has_printed_comes_first() {
    both(|program| {
        let (out, stdout, stderr) = run(program, &["with-c"]);
        assert_eq!((out.status.code(), stdout.as_str()), (Some(0), "ab\ncd e\nfg\n"), "{stderr}");
    });
}

#[test]
fn pieces_of_any_size_come_out_as_they_are() {
    let mut want = Vec::new();
    let mut before = 0;
    for size in [0, 1, 8190, 8191, 8192, 8193, 65534, 65535, 65536, 65537, 200_000, 7, 0] {
        want.extend((0..size).map(|i| (i % 251) as u8));
        want.extend(format!("<{before}>\n").bytes());
        before = size;
    }
    both(|program| assert!(run(program, &["sizes"]).0.stdout == want));
}

/// Each line is whole, and each task has written its own from 0 on without a hole. Gives how many each task has.
fn lines_of_tasks(stdout: &str) -> [usize; 8] {
    let mut next = [0; 8];
    assert!(stdout.is_empty() || stdout.ends_with('\n'), "the last line has no end");
    for line in stdout.lines() {
        let words: Vec<_> = line.split(' ').collect();
        let &["task", task, "line", i, "end"] = words.as_slice() else { panic!("not a whole line: {line:?}") };
        let task: usize = task.parse().expect("the number of the task");
        assert_eq!(i.parse(), Ok(next[task]), "task {task}");
        next[task] += 1;
    }
    next
}

#[test]
fn lines_of_several_tasks_stay_whole() {
    both(|program| {
        let (out, stdout, stderr) = run(program, &["tasks", "20000"]);
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        assert_eq!(lines_of_tasks(&stdout), [20000; 8]);
    });
}

/// The first task prints while the new owner of the writer is already writing.
#[test]
fn a_writer_that_goes_to_another_task_loses_nothing() {
    let count = 2000;
    let mut want: Vec<String> = (0..count).flat_map(|i| [format!("head {i}"), format!("started {i}")]).collect();
    want.extend((0..count).flat_map(|i| (0..20).map(move |k| format!("row {i} {k}"))));
    want.sort();
    both(|program| {
        let (out, stdout, stderr) = run(program, &["handed-on", &count.to_string()]);
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        let mut got: Vec<_> = stdout.lines().collect();
        got.sort_unstable();
        assert!(got == want, "{} of {} lines", got.len(), want.len());
    });
}

/// A task has given one writer away and prints while the new owner writes. What it has collected in another one comes first.
#[test]
fn a_print_comes_after_the_writer_that_stayed() {
    let count = 5000;
    both(|program| {
        let (out, stdout, stderr) = run(program, &["one-given", &count.to_string()]);
        assert_eq!(out.status.code(), Some(0), "{stderr}");
        let at: std::collections::HashMap<_, _> = stdout.lines().enumerate().map(|(i, line)| (line, i)).collect();
        assert_eq!(at.len(), count * 33);
        let late = (0..count).filter(|i| at[&*format!("own {i}")] > at[&*format!("printed {i}")]).count();
        assert_eq!(late, 0, "prints that came before what their task has collected");
    });
}

/// All other tasks are in the middle of writing when the program ends.
#[test]
fn an_end_in_the_middle_of_writing_leaves_only_whole_lines() {
    both(|program| {
        for ms in ["1", "5", "20"] {
            let (out, stdout, stderr) = run(program, &["exit-race", ms]);
            assert_eq!(out.status.code(), Some(3), "{stderr}");
            lines_of_tasks(&stdout);
            let (out, stdout, _) = run(program, &["panic-race", ms]);
            assert_eq!(out.status.code(), None);
            lines_of_tasks(&stdout);
        }
    });
}

/// Runs the program with a file that can't get larger than 10 or 20 KB, depending on the shell.
fn with_a_full_disk(program: &Path, args: &str) -> (Option<i32>, String, String) {
    let file = program.with_extension(format!("{}.txt", args.replace(' ', "-")));
    let script = format!("trap '' XFSZ; ulimit -f 20; exec {} {args} > {}", program.display(), file.display());
    let out = Command::new("sh").args(["-c", &script]).output().expect("run a shell");
    let written = std::fs::read_to_string(&file).expect("what is written");
    (out.status.code(), written, String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn a_full_disk_is_not_silent() {
    both(|program| {
        let (code, written, stderr) = with_a_full_disk(program, "many 20000");
        assert_eq!((code, stderr.as_str()), (Some(1), "error: can't write the output: File too large\n"));
        assert!(written.len() >= 10240 && lines(20000).starts_with(&written), "{} bytes", written.len());
        // `flush` tells the program, so it decides itself what happens.
        let (code, _, stderr) = with_a_full_disk(program, "heard 20000");
        assert_eq!((code, stderr.as_str()), (Some(0), "heard: File too large\n"));
    });
}

/// The writing end of a pipe that nobody can read. On macOS, a program that another test starts just when the pipe is made
/// has the reading end too, until it ends. A pipe that has lost its last reader never gets another one.
fn without_reader() -> PipeWriter {
    for _ in 0..100 {
        let (reader, mut writer) = std::io::pipe().expect("a pipe");
        drop(reader);
        match writer.write(b"x") {
            Ok(_) => {} // somebody has it, so this needs another pipe
            Err(err) if err.kind() == ErrorKind::BrokenPipe => return writer,
            Err(err) => panic!("{err}"),
        }
    }
    panic!("each of 100 pipes still had a reader");
}

/// Nobody reads the pipe any more, as with `| head -1`. As for `print`, the signal ends the program without a message. If
/// whoever started it has switched that off, the program goes on, and only `flush` tells it.
#[test]
fn a_closed_pipe_is_quiet() {
    both(|program| {
        let run = |before: &str, how: &str| {
            let writer = without_reader();
            let script = format!("{before}exec {} {how}", program.display());
            let out = Command::new("sh").args(["-c", &script]).stdout(writer).output().expect("run a shell");
            (out.status.signal(), out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
        };
        let quiet = String::new;
        for how in ["many 3", "many 200000", "exit 3", "heard 3", "exit-race 100000"] {
            assert_eq!(run("", how), (Some(13), None, quiet()), "{how}");
        }
        for (how, code, said) in [
            ("many 3", 0, quiet()),
            ("many 200000", 0, quiet()),
            ("exit 7", 7, quiet()),
            ("exit-race 5", 3, quiet()),
            ("heard 3", 0, "heard: Broken pipe\n".to_string()),
        ] {
            assert_eq!(run("trap '' PIPE; ", how), (None, Some(code), said), "{how}");
        }
    });
}

/// Whoever starts a program can leave out its output, so nobody misses anything.
#[test]
fn no_output_at_all_is_not_an_error() {
    both(|program| {
        for how in ["many 3", "many 200000", "heard 3"] {
            let script = format!("exec {} {how} >&-", program.display());
            let out = Command::new("sh").args(["-c", &script]).output().expect("run a shell");
            assert_eq!((out.status.code(), String::from_utf8_lossy(&out.stderr).as_ref()), (Some(0), ""), "{how}");
        }
    });
}

/// Whoever reads can set the pipe so that a write never waits. The program waits by itself then.
#[test]
fn a_slow_reader_gets_everything() {
    both(|program| {
        let (mut reader, writer) = UnixStream::pair().expect("two ends");
        writer.set_nonblocking(true).expect("an end that never waits");
        let mut child = Command::new(program)
            .args(["many", "200000"])
            .stdout(Stdio::from(OwnedFd::from(writer)))
            .spawn()
            .expect("run the program");
        let mut got = Vec::new();
        let mut part = [0; 4096];
        loop {
            let count = reader.read(&mut part).expect("the output");
            if count == 0 {
                break;
            }
            got.extend_from_slice(&part[..count]);
            if got.len() < 200_000 {
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        assert_eq!(child.wait().expect("the end of the program").code(), Some(0));
        assert!(got == lines(200_000).as_bytes(), "{} bytes", got.len());
    });
}

/// Only a program that collects output has the code for it.
#[test]
fn other_programs_have_nothing_of_it() {
    let emitted = |code: &str| {
        let source = Source::new("collected_output_c", code);
        String::from_utf8(source.kraken(&["emit-c"]).stdout).expect("the C code")
    };
    let without = emitted("import \"std/os\"\n\nfn main() {\n    print(\"a\")\n    os.exit(3)\n}\n");
    assert!(without.contains("kr_os_exit(") && !without.contains("define KR_WRITERS") && !without.contains("KrWriter"));
    let with = emitted("import \"std/os\"\n\nfn main() {\n    let mut out = os.output()\n    out.write_str(\"a\")\n}\n");
    assert!(with.contains("define KR_WRITERS") && with.contains("KrWriter"));
}

/// A file collects nothing, so `flush` could do nothing there.
#[test]
fn flush_on_a_file_says_what_there_is() {
    let code = r#"import "std/fs"

fn end(file: &mut fs.File) fails str { try file.flush() }

fn main() fails str {
    let mut file = try fs.create("x")
    try file.flush()
    try end(&mut file)
}
"#;
    let out = Source::new("flush", code).kraken(&["check"]);
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(said.contains("error: `std/fs.File` has no method `flush`"), "{said}");
    let help = "= help: a `File` writes at once; `sync()` waits until everything is on the disk";
    assert_eq!(said.matches(help).count(), 2, "{said}");
}
