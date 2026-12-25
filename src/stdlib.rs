//! Pure-Kraken standard library modules bundled into the compiler binary.

use std::path::PathBuf;

include!(concat!(env!("OUT_DIR"), "/stdlib_files.rs"));

/// True if `name` (such as `"collections"` or `"http"`) is a bundled standard library module.
pub fn has_module(name: &str) -> bool {
    MODULES.binary_search(&name).is_ok()
}

/// The `(file_name, source_text)` entries for a bundled module, in sorted file-name order.
pub fn files(module: &str) -> impl Iterator<Item = (&'static str, &'static str)> {
    FILES
        .iter()
        .filter(move |&&(m, _, _)| m == module)
        .map(|&(_, file, src)| (file, src))
}

/// The virtual path used for a bundled standard library file in `Project::files` and diagnostics.
pub fn virtual_path(module: &str, file_name: &str) -> PathBuf {
    PathBuf::from(format!("<std>/{module}/{file_name}"))
}

/// Comma-separated list of bundled `std/*` module paths for diagnostics.
pub fn available_list() -> String {
    MODULES
        .iter()
        .map(|name| format!("\"std/{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expected_modules_are_bundled_and_sorted() {
        for expected in [
            "collections",
            "docs",
            "encoding",
            "hash",
            "http",
            "json",
            "markdown",
            "path",
            "template",
        ] {
            assert!(has_module(expected), "missing bundled module {expected}");
            assert!(
                files(expected).next().is_some(),
                "bundled module {expected} has no files"
            );
        }
        assert!(!has_module("website"));
        assert!(!has_module("main"));
        assert!(MODULES.windows(2).all(|w| w[0] < w[1]));
        assert!(FILES.windows(2).all(|w| (w[0].0, w[0].1) < (w[1].0, w[1].1)));
        for &(module, file, src) in FILES {
            assert!(has_module(module));
            assert!(file.ends_with(".kr"));
            assert!(!src.is_empty());
        }
    }
}
