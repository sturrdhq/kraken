use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;

fn main() {
    println!("cargo:rerun-if-changed=stdlib");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let stdlib_dir = manifest_dir.join("stdlib");

    let mut modules: Vec<(String, Vec<String>)> = Vec::new();

    if let Ok(entries) = fs::read_dir(&stdlib_dir) {
        let mut dirs: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if !path.is_dir() {
                    return None;
                }
                let name = entry.file_name().into_string().ok()?;
                if name.starts_with('.') || name == "website" {
                    return None;
                }
                Some((name, path))
            })
            .collect();
        dirs.sort_by(|a, b| a.0.cmp(&b.0));

        for (module_name, dir_path) in dirs {
            println!("cargo:rerun-if-changed=stdlib/{module_name}");
            let mut files: Vec<String> = fs::read_dir(&dir_path)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let path = entry.path();
                    if !path.is_file() {
                        return None;
                    }
                    let file_name = entry.file_name().into_string().ok()?;
                    if file_name.starts_with('.') || !file_name.ends_with(".kr") {
                        return None;
                    }
                    Some(file_name)
                })
                .collect();
            files.sort();
            if files.is_empty() {
                continue;
            }
            for file_name in &files {
                println!("cargo:rerun-if-changed=stdlib/{module_name}/{file_name}");
            }
            modules.push((module_name, files));
        }
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let out_path = out_dir.join("stdlib_files.rs");
    let mut out = fs::File::create(&out_path).expect("create stdlib_files.rs");

    writeln!(out, "pub static MODULES: &[&str] = &[").expect("write MODULES header");
    for (module_name, _) in &modules {
        writeln!(out, "    {module_name:?},").expect("write module name");
    }
    writeln!(out, "];\n").expect("write MODULES footer");

    writeln!(out, "pub static FILES: &[(&str, &str, &str)] = &[").expect("write FILES header");
    for (module_name, files) in &modules {
        for file_name in files {
            let rel = format!("/stdlib/{module_name}/{file_name}");
            writeln!(
                out,
                "    ({module_name:?}, {file_name:?}, include_str!(concat!(env!(\"CARGO_MANIFEST_DIR\"), {rel:?}))),"
            )
            .expect("write file entry");
        }
    }
    writeln!(out, "];").expect("write FILES footer");
}
