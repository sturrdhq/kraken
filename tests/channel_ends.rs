//! The two ends of a channel, in Kraken and in Rust: `tests/channels/ends.kr` and `ends.rs` have to print the same.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn output(command: &mut Command) -> String {
    let out = command.output().unwrap();
    let errors = String::from_utf8_lossy(&out.stderr);
    // The tasks that crash on purpose make the exit code of the Kraken program 1.
    assert!(!errors.contains("error:"), "{errors}");
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn both_ends_do_the_same_as_in_rust() {
    let programs = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/channels"));
    let dir = std::env::temp_dir().join(format!("kraken_channel_ends_{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();

    let rust = dir.join("rust");
    let built = Command::new("rustc")
        .args(["-O", "--edition", "2024", "-o"])
        .arg(&rust)
        .arg(programs.join("ends.rs"))
        .output();
    let built = built.expect("rustc is needed for this test");
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let want = output(&mut Command::new(rust));
    assert!(want.lines().count() > 40, "{want}");

    for release in [false, true] {
        let app = dir.join(format!("kraken_{release}"));
        let mut build = Command::new(env!("CARGO_BIN_EXE_kraken"));
        build
            .arg("build")
            .arg(programs.join("ends.kr"))
            .arg("-o")
            .arg(&app);
        if release {
            build.arg("--release");
        }
        let built = build.output().unwrap();
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
        assert_eq!(output(&mut Command::new(app)), want, "release: {release}");
    }
    let _ = fs::remove_dir_all(&dir);
}
