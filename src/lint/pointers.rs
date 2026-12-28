//! `==` between two pointers, in a project that was written before Kraken 0.7. There it asked whether both lead to the
//! same place in memory, and now it compares the values.

use std::path::Path;

use super::{Fix, Lint, Severity};
use crate::analysis::{Analysis, Comparison};
use crate::manifest;
use crate::span::Span;

/// The first Kraken where `==` between two pointers compares the values.
const SINCE: &str = "0.7";

/// `path` is the open file, whose `kraken.toml` says what it was written for.
pub fn advice(src: &str, path: &Path, analysis: &Analysis) -> Vec<Lint> {
    let found = analysis.comparisons.iter().filter(|found| found.sides.is_some() || analysis.compares_a_pointer(&found.ty));
    let found: Vec<&Comparison> = found.collect();
    if found.is_empty() || !manifest::is_written_before(path, SINCE) {
        return Vec::new();
    }
    let has_own = analysis.symbols.iter().any(|symbol| symbol.name == "same_place");
    found.into_iter().filter_map(|found| lint(src, found, has_own)).collect()
}

/// `has_own` means that `same_place` is something else in this program.
fn lint(src: &str, found: &Comparison, has_own: bool) -> Option<Lint> {
    let Comparison { op, span, sides, ty } = found;
    let (what, old, fix) = match sides {
        Some(sides) => {
            let not = if *op == "!=" { "!" } else { "" };
            let [left, right] = sides.map(|side| src.get(side.start..side.end));
            let form = format!("{not}same_place({}, {})", left?, right?);
            let fix = Fix { title: format!("Write `{form}`"), safe: true, edits: vec![(*span, form.clone())] };
            (format!("`{op}` between two pointers compares the values"), format!("write `{form}`"), Some(fix))
        }
        // The pointers are somewhere inside, so there is no short form for the old meaning.
        None => {
            let what = format!("`{op}` compares the values behind the pointers in a `{ty}`");
            (what, "compare these pointers one by one with `same_place(a, b)`".to_string(), None)
        }
    };
    Some(Lint {
        rule: "pointer-equality",
        severity: Severity::Warning,
        code: None,
        message: format!("{what} since Kraken {SINCE}"),
        span: *span,
        labels: Vec::new(),
        notes: vec!["before, it asked whether they lead to the same place in memory".to_string()],
        help: Some(format!(
            "for the old meaning, {old}. If the values are right here, set `kraken = \"{SINCE}\"` in `kraken.toml`, and \
             this goes away"
        )),
        fix: fix.filter(|_| !has_own),
        more: Vec::new(),
        unused: false,
    })
}
