//! `kraken_version::version!()` is the version of the compiler as text, such as `0.2.0 (d9cdaff0, 2026-12-27)`.
//!
//! This is a macro and not a part of `build.rs`, because cargo expands it only when it compiles the compiler anyway. A
//! build script would have to run after each edit to be right, and then cargo compiles every file in `tests/` again.

mod commit;

use proc_macro::{Literal, TokenStream, TokenTree};
use std::env;
use std::path::Path;

/// The version in `Cargo.toml` of the crate that uses this, and its commit if there is one.
#[proc_macro]
pub fn version(_: TokenStream) -> TokenStream {
    let of_cargo = |name| env::var(name).unwrap_or_else(|_| panic!("cargo sets {name}"));
    let mut version = of_cargo("CARGO_PKG_VERSION");
    if let Some(commit) = commit::of(Path::new(&of_cargo("CARGO_MANIFEST_DIR"))) {
        version += &format!(" ({commit})");
    }
    TokenTree::from(Literal::string(&version)).into()
}
