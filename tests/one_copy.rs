//! The `kraken` program contains the runtime, the standard library and the source of the C libraries. Each of these
//! texts has to be in it only once. As a `const`, a text can be there again for each part of the compiler that uses
//! it, so they are `static`.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Shorter texts don't matter.
const LARGE: usize = 1000;
const PIECE: usize = 256;
const STEP: usize = 64;
const SURELY_THERE: [&str; 5] = ["/source.tar.gz", "/sqlite3.c", "/libdeflate.c", "/tasks.h", "/json.kr"];

/// How often each piece is in `bytes`. This has to be quick for a program of 50 MB, so it only looks at each 64th
/// place. Wherever a piece begins, exactly one of these places is in its first 64 bytes.
fn count(bytes: &[u8], pieces: &[&[u8]]) -> Vec<usize> {
    let mut parts: HashMap<&[u8], Vec<(usize, usize)>> = HashMap::new();
    for (i, piece) in pieces.iter().enumerate() {
        for at in 0..STEP {
            parts.entry(&piece[at..at + STEP]).or_default().push((i, at));
        }
    }
    let mut found = vec![0; pieces.len()];
    for (k, part) in bytes.chunks_exact(STEP).enumerate() {
        for &(i, at) in parts.get(part).into_iter().flatten() {
            if (k * STEP).checked_sub(at).is_some_and(|start| bytes[start..].starts_with(pieces[i])) {
                found[i] += 1;
            }
        }
    }
    found
}

fn add_files(dir: &Path, texts: &mut Vec<(String, Vec<u8>)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            add_files(&path, texts);
        } else if path.extension().is_none_or(|e| e != "rs") {
            texts.push((path.display().to_string(), fs::read(&path).unwrap()));
        }
    }
}

#[test]
fn each_large_text_is_in_the_program_once() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut texts = Vec::new();
    add_files(&root.join("src"), &mut texts);
    add_files(&root.join("stdlib"), &mut texts);
    for file in ["src/runtime.rs", "src/stdlib.rs", "src/parallel_build.rs"] {
        let code = fs::read_to_string(root.join(file)).unwrap();
        for (at, start) in code.match_indices("r#\"") {
            let text = code[at + start.len()..].split("\"#").next().unwrap();
            texts.push((format!("{file}:{}", code[..at].matches('\n').count() + 1), text.into()));
        }
    }
    texts.retain(|(_, text)| text.len() >= LARGE);

    // Of each text one piece from the middle and one from the end: a part of a text can also be there again.
    let pieces: Vec<&[u8]> = texts
        .iter()
        .flat_map(|(_, text)| [text.len() / 2 - PIECE / 2, text.len() - PIECE].map(|at| &text[at..at + PIECE]))
        .collect();
    let program = fs::read(env!("CARGO_BIN_EXE_kraken")).unwrap();
    let found = count(&program, &pieces);
    // Some pieces are the same in two texts.
    let all = texts.iter().map(|(_, text)| text.as_slice()).collect::<Vec<_>>().concat();
    let expected = count(&all, &pieces);

    let mut twice = Vec::new();
    for (i, (name, text)) in texts.iter().enumerate() {
        let n = (2 * i..2 * i + 2).map(|k| found[k].div_ceil(expected[k])).max().unwrap();
        if n > 1 {
            twice.push(format!("{n} times {name} ({} bytes)", text.len()));
        }
        // Otherwise this could pass because it finds nothing.
        if SURELY_THERE.iter().any(|file| name.ends_with(file)) {
            assert!(n > 0, "{name} is not in the program");
        }
    }
    assert!(twice.is_empty(), "make them `static`, not `const`:\n{}", twice.join("\n"));
}
