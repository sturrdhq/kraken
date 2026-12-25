use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn kraken_bin() -> &'static str {
    env!("CARGO_BIN_EXE_kraken")
}

fn write_temp_kr(name: &str, src: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "kraken_cli_test_{name}_{}_{id}.kr",
        std::process::id()
    ));
    fs::write(&path, src).expect("failed to write temp .kr file");
    path
}

#[test]
fn cli_help_documents_overflow_flag() {
    let out = Command::new(kraken_bin())
        .arg("--help")
        .output()
        .expect("failed to launch kraken");
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("--overflow=auto|check|wrap"),
        "expected --overflow flag in usage text, got:\n{stderr}"
    );
}

#[test]
fn cli_invalid_overflow_mode_fails_cleanly() {
    let src = write_temp_kr("invalid_ovf", "fn main() { print(1) }\n");
    for subcmd in ["run", "build"] {
        let out = Command::new(kraken_bin())
            .args([subcmd, "--overflow=foo"])
            .arg(&src)
            .output()
            .expect("failed to launch kraken");
        assert!(
            !out.status.success(),
            "kraken {subcmd} --overflow=foo should fail"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("invalid overflow mode `foo`"),
            "kraken {subcmd}: expected clean overflow error, got:\n{stderr}"
        );
    }
    let _ = fs::remove_file(&src);
}

#[test]
fn cli_run_and_build_overflow_modes() {
    let src = write_temp_kr(
        "ovf_modes",
        "fn main() {\n    let a: i8 = i8.max\n    print(a + 1i8)\n}\n",
    );

    // 1. `kraken run --debug` (default auto) panics on overflow.
    let dbg_run = Command::new(kraken_bin())
        .args(["run", "--debug"])
        .arg(&src)
        .output()
        .expect("kraken run --debug failed to launch");
    assert!(
        !dbg_run.status.success(),
        "expected panic in `kraken run --debug`"
    );
    assert!(
        String::from_utf8_lossy(&dbg_run.stderr).contains("integer overflow"),
        "stderr: {}",
        String::from_utf8_lossy(&dbg_run.stderr)
    );

    // 2. `kraken run --release` (default auto) wraps cleanly.
    let rel_run = Command::new(kraken_bin())
        .args(["run", "--release"])
        .arg(&src)
        .output()
        .expect("kraken run --release failed to launch");
    assert!(
        rel_run.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&rel_run.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&rel_run.stdout), "-128\n");

    // 3. `kraken run --release --overflow=check` panics on overflow.
    let rel_chk = Command::new(kraken_bin())
        .args(["run", "--release", "--overflow=check"])
        .arg(&src)
        .output()
        .expect("kraken run --release --overflow=check failed to launch");
    assert!(
        !rel_chk.status.success(),
        "expected panic in `kraken run --release --overflow=check`"
    );
    assert!(
        String::from_utf8_lossy(&rel_chk.stderr).contains("integer overflow"),
        "stderr: {}",
        String::from_utf8_lossy(&rel_chk.stderr)
    );

    // 4. `kraken run --debug --overflow=wrap` wraps cleanly.
    let dbg_wrap = Command::new(kraken_bin())
        .args(["run", "--debug", "--overflow=wrap"])
        .arg(&src)
        .output()
        .expect("kraken run --debug --overflow=wrap failed to launch");
    assert!(
        dbg_wrap.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dbg_wrap.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&dbg_wrap.stdout), "-128\n");

    // 5. `kraken build` honours --debug / --release / --overflow=check / --overflow=wrap.
    let pid = std::process::id();
    let cases: &[(&str, &[&str], bool)] = &[
        ("b_dbg", &["--debug"], true),
        ("b_rel", &["--release"], false),
        ("b_rel_chk", &["--release", "--overflow=check"], true),
        ("b_dbg_wrap", &["--debug", "--overflow=wrap"], false),
    ];
    for (tag, flags, expect_panic) in cases {
        let bin = std::env::temp_dir().join(format!("kraken_cli_{tag}_{pid}"));
        let build = Command::new(kraken_bin())
            .arg("build")
            .arg(&src)
            .arg("-o")
            .arg(&bin)
            .args(*flags)
            .output()
            .expect("kraken build failed to launch");
        assert!(
            build.status.success(),
            "kraken build {flags:?} failed:\n{}",
            String::from_utf8_lossy(&build.stderr)
        );
        let run = Command::new(&bin).output().expect("built binary failed");
        let _ = fs::remove_file(&bin);
        let _ = fs::remove_dir_all(format!("{}.dSYM", bin.display()));
        if *expect_panic {
            assert!(
                !run.status.success()
                    && String::from_utf8_lossy(&run.stderr).contains("integer overflow"),
                "{tag}: expected overflow panic, got status={:?} stderr={}",
                run.status,
                String::from_utf8_lossy(&run.stderr)
            );
        } else {
            assert!(
                run.status.success(),
                "{tag}: expected wrapping success, stderr={}",
                String::from_utf8_lossy(&run.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&run.stdout), "-128\n");
        }
    }

    let _ = fs::remove_file(&src);
}

#[test]
fn cli_run_readable_print_end_to_end() {
    let src = write_temp_kr(
        "readable_print",
        r#"
struct Node { value: int, next: Node? }
enum Expr { Num(int), Add(Expr, Expr) }

fn main() {
    let xs = [1, 2, 3]
    let m: [str: int] = [str("a"): 1]
    let n = Node(value: 1, next: Node(value: 2, next: none))
    let e = Expr.Add(Expr.Num(1), Expr.Num(2))
    print(xs)
    print(m)
    print(n)
    print(e)
}
"#,
    );
    let out = Command::new(kraken_bin())
        .arg("run")
        .arg(&src)
        .output()
        .expect("kraken run failed to launch");
    let _ = fs::remove_file(&src);
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "[1, 2, 3]\n{\"a\": 1}\nNode(value: 1, next: Node(value: 2, next: none))\nAdd(Num(1), Num(2))\n"
    );
}
