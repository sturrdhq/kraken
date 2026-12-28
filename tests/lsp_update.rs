//! `kraken lsp` goes on as the new program after `kraken` was installed again, without losing what isn't saved.

mod common;

use common::limit::{InTime, LIMIT, Watch};
use std::env;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const KRAKEN: &str = env!("CARGO_BIN_EXE_kraken");

/// An editor with a `kraken` of its own, in a folder that is removed at the end.
struct Editor {
    folder: PathBuf,
    server: Child,
    _watch: Watch,
    input: ChildStdin,
    messages: Receiver<String>,
}

impl Editor {
    fn new(name: &str) -> Editor {
        let folder = env::temp_dir().join(format!("kraken_lsp_update_{name}_{}", std::process::id()));
        fs::create_dir_all(&folder).expect("creates the folder");
        let folder = fs::canonicalize(folder).expect("is there");
        fs::copy(KRAKEN, folder.join("kraken")).expect("copies kraken");
        let mut server = Command::new(folder.join("kraken"));
        // The texts that go to the new program are in here for a moment.
        let server = server.arg("lsp").env("TMPDIR", &folder).stdin(Stdio::piped()).stdout(Stdio::piped());
        let (mut server, watch) = server.spawn_within(LIMIT).expect("starts the server");
        let input = server.stdin.take().expect("a pipe");
        let mut output = BufReader::new(server.stdout.take().expect("a pipe"));
        let (sender, messages) = mpsc::channel();
        thread::spawn(move || {
            let mut line = String::new();
            while output.read_line(&mut line).is_ok_and(|count| count > 0) {
                if let Some(length) = line.strip_prefix("Content-Length: ") {
                    // The empty line comes first.
                    let mut text = vec![0; 2 + length.trim().parse::<usize>().expect("a number")];
                    output.read_exact(&mut text).expect("a whole message");
                    let text = String::from_utf8(text).expect("text");
                    if sender.send(text).is_err() {
                        return;
                    }
                }
                line.clear();
            }
        });
        let mut editor = Editor { folder, server, _watch: watch, input, messages };
        editor.send(r#"{"id":1,"method":"initialize","params":{"capabilities":{}}}"#);
        // The program has to run before another one can take its place.
        editor.wait_for("\"id\":1,");
        editor.send(r#"{"method":"initialized","params":{}}"#);
        editor
    }

    /// In the way of `cp` to another name, and then `mv -f`.
    fn install(&self, program: &[u8]) {
        let new = self.folder.join("kraken.new");
        fs::copy(KRAKEN, &new).expect("copies kraken");
        // Writing keeps the right to run it.
        fs::write(&new, program).expect("writes the program");
        fs::rename(new, self.folder.join("kraken")).expect("replaces kraken");
    }

    /// Waits until the server tries a new program. The texts for it are in a file then.
    fn wait_for_trial(&self) {
        let files = || fs::read_dir(&self.folder).expect("is a folder").flatten();
        while !files().any(|file| file.file_name().to_string_lossy().starts_with("kraken-lsp-")) {
            thread::sleep(Duration::from_millis(20));
        }
    }

    fn send(&mut self, text: &str) {
        self.input.write_all(message(text).as_bytes()).expect("the server reads");
    }

    fn open(&mut self, text: &str) {
        self.send(&format!(r#"{{"method":"textDocument/didOpen","params":{{"textDocument":{{"uri":"file:///nowhere/a.kr","text":"{text}"}}}}}}"#));
    }

    /// The first message with this in it.
    fn wait_for(&self, what: &str) -> String {
        let next = || self.messages.recv_timeout(Duration::from_secs(120));
        std::iter::from_fn(|| next().ok()).find(|text| text.contains(what)).unwrap_or_else(|| panic!("no {what}"))
    }

    fn hover(&mut self, id: usize) -> String {
        self.send(&hover(id));
        self.wait_for(&format!("\"id\":{id},"))
    }

    fn close(mut self) {
        self.send(r#"{"id":99,"method":"shutdown"}"#);
        self.wait_for("\"id\":99,");
        self.send(r#"{"method":"exit"}"#);
        let status = self.server.wait().expect("ends");
        assert_eq!(status.code(), Some(0));
        let left: Vec<_> = fs::read_dir(&self.folder).expect("is a folder").map(|file| file.expect("a file").file_name()).collect();
        assert_eq!(left, ["kraken"], "only the program is left");
        fs::remove_dir_all(&self.folder).expect("removes the folder");
    }
}

fn message(text: &str) -> String {
    format!("Content-Length: {}\r\n\r\n{text}", text.len())
}

fn hover(id: usize) -> String {
    format!(r#"{{"id":{id},"method":"textDocument/hover","params":{{"textDocument":{{"uri":"file:///nowhere/a.kr"}},"position":{{"line":0,"character":4}}}}}}"#)
}

#[test]
fn the_new_program_goes_on() {
    let mut editor = Editor::new("goes_on");
    editor.open("fn unsaved() -> int { return true }");
    editor.wait_for("type mismatch");
    let program = fs::read(KRAKEN).expect("reads kraken");
    for id in [10, 20] {
        // The editor can be in the middle of a message at that moment.
        let question = message(&hover(id));
        let (first, second) = question.split_at(question.len() - 40 * (id / 10));
        editor.input.write_all(first.as_bytes()).expect("the server reads");
        editor.install(&program);
        editor.wait_for("The language server goes on");
        editor.input.write_all(second.as_bytes()).expect("the server reads");
        let answer = editor.wait_for(&format!("\"id\":{id},"));
        assert!(answer.contains("fn unsaved() -> int"), "{answer}");
    }
    editor.close();
}

#[test]
fn a_broken_program_changes_nothing() {
    let mut editor = Editor::new("broken");
    editor.open("fn unsaved() {}");
    let program = fs::read(KRAKEN).expect("reads kraken");
    // On Linux, the last three quarters of a debug build are only for debuggers, so half of it still runs.
    editor.install(&program[..program.len() / 100]);
    editor.wait_for("was installed again, but it doesn't run");
    let answer = editor.hover(10);
    assert!(answer.contains("fn unsaved()"), "{answer}");
    // The next one is right again.
    editor.install(&program);
    editor.wait_for("The language server goes on");
    let answer = editor.hover(20);
    assert!(answer.contains("fn unsaved()"), "{answer}");
    editor.close();
}

#[test]
fn a_program_that_cannot_go_on_needs_a_restart() {
    let mut editor = Editor::new("restart");
    editor.open("fn unsaved() {}");
    editor.install(b"#!/bin/sh\n[ \"$1\" = --version ] && echo 'kraken 0.0.9'\n");
    let shown = editor.wait_for("Restart the language server or the editor");
    assert!(shown.contains("window/showMessage") && shown.contains("\"type\":2"), "{shown}");
    let answer = editor.hover(10);
    assert!(answer.contains("fn unsaved()"), "{answer}");
    editor.close();
}

/// It hangs for ten minutes, but the server doesn't: not with the next program, and not at the end.
#[test]
fn a_program_that_hangs_stops_nothing() {
    let mut editor = Editor::new("hangs");
    editor.open("fn unsaved() {}");
    let program = fs::read(KRAKEN).expect("reads kraken");
    editor.install(b"#!/bin/sh\nexec sleep 600\n");
    editor.wait_for_trial();
    editor.install(&program);
    let shown = editor.messages.iter().find(|text| text.contains("window/")).expect("the server runs");
    assert!(shown.contains("The language server goes on"), "{shown}");
    let answer = editor.hover(10);
    assert!(answer.contains("fn unsaved()"), "{answer}");
    editor.install(b"#!/bin/sh\nexec sleep 600\n");
    editor.wait_for_trial();
    editor.close();
}

/// Some editors ask something every second.
#[test]
fn an_editor_that_is_never_quiet_gets_the_new_program() {
    let mut editor = Editor::new("never_quiet");
    editor.open("fn unsaved() {}");
    editor.install(&fs::read(KRAKEN).expect("reads kraken"));
    let start = Instant::now();
    for id in 10.. {
        editor.send(&hover(id));
        thread::sleep(Duration::from_millis(500));
        if editor.messages.try_iter().any(|text| text.contains("The language server goes on")) {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(120), "still the old program");
    }
    editor.close();
}
