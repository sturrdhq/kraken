//! `==` between two pointers, in a project that was written before Kraken 0.6. There it asked whether both lead to the
//! same place in memory, and now it compares the values.

use std::path::Path;

use super::{Fix, Lint, Severity};
use crate::analysis::Analysis;
use crate::ast::BinaryOp;
use crate::manifest;
use crate::span::Span;

/// The first Kraken where `==` between two pointers compares the values.
const SINCE: &str = "0.6";

/// `path` is the open file, whose `kraken.toml` says what it was written for.
pub fn advice(src: &str, path: &Path, analysis: &Analysis) -> Vec<Lint> {
    if analysis.compared_pointers.is_empty() || !manifest::is_written_before(path, SINCE) {
        return Vec::new();
    }
    let has_own = analysis.symbols.iter().any(|symbol| symbol.name == "same_place");
    let found = analysis.compared_pointers.iter();
    found.filter_map(|(op, whole, sides)| lint(src, *op, *whole, *sides, has_own)).collect()
}

/// `has_own` means that `same_place` is something else in this program.
fn lint(src: &str, op: BinaryOp, span: Span, sides: [Span; 2], has_own: bool) -> Option<Lint> {
    let not = if op == BinaryOp::NotEq { "!" } else { "" };
    let [left, right] = sides.map(|side| src.get(side.start..side.end));
    let form = format!("{not}same_place({}, {})", left?, right?);
    let fix = Fix { title: format!("Write `{form}`"), safe: true, edits: vec![(span, form.clone())] };
    Some(Lint {
        rule: "pointer-equality",
        severity: Severity::Warning,
        code: None,
        message: format!("`{}` between two pointers compares the values since Kraken {SINCE}", op.as_str()),
        span,
        labels: Vec::new(),
        notes: vec!["before, it asked whether both lead to the same place in memory".to_string()],
        help: Some(format!(
            "for the old meaning, write `{form}`. If the values are right here, set `kraken = \"{SINCE}\"` in \
             `kraken.toml`, and this goes away"
        )),
        fix: (!has_own).then_some(fix),
        more: Vec::new(),
        unused: false,
    })
}
