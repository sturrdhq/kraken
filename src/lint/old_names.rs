//! Advice for a function of the library that is called by the name that it had before.

use super::{Fix, Lint, Severity};
use crate::analysis::Analysis;
use crate::span::Span;

pub fn advice(src: &str, analysis: &Analysis) -> Vec<Lint> {
    let renamed = analysis.symbols.iter().filter_map(|symbol| Some((symbol, symbol.old_name?)));
    let uses = renamed.flat_map(|(symbol, old)| symbol.uses.iter().map(move |at| (&symbol.name, old, *at)));
    // Other files start after this one ends.
    uses.filter(|(_, old, at)| src.get(at.start..at.end) == Some(old)).map(|(now, old, at)| lint(now, old, at)).collect()
}

fn lint(now: &str, old: &str, span: Span) -> Lint {
    Lint {
        rule: "old-name",
        severity: Severity::Warning,
        code: None,
        message: format!("`{old}` is called `{now}` now"),
        span,
        labels: Vec::new(),
        notes: Vec::new(),
        help: Some(format!("write `{now}`, which is the same function")),
        fix: Some(Fix { title: format!("Rename to `{now}`"), safe: true, edits: vec![(span, now.to_string())] }),
        more: Vec::new(),
        unused: false,
    }
}
