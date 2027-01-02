//! Pages about the libraries of a project, from their public names and the `///` comments above them. They are written
//! like the reference of a module in `std/`.

use std::collections::HashMap;
use std::path::Path;

use crate::ast::{ExprKind, Field, FnDecl, Item};
use crate::diagnostics::shown;
use crate::lexer::lex_with_recovery;
use crate::lsp::comment_at_the_start;
use crate::modules::{self, LoadedFile, Module, Unsaved};
use crate::span::Span;
use crate::token::{Token, TokenKind};
use crate::{libraries, manifest};

/// Why there are no pages, although the project names libraries.
pub struct CannotRead;

/// The name and the text of a page for each module of the libraries that the `kraken.toml` of the current folder names.
/// This never downloads one.
pub fn pages() -> Result<Vec<(String, String)>, CannotRead> {
    let Some(root) = manifest::find_root() else { return Ok(Vec::new()) };
    let manifest = manifest::load(root).map_err(|_| CannotRead)?;
    if manifest.dependencies.is_empty() {
        return Ok(Vec::new());
    }
    let first = manifest.entry.clone().or_else(|| libraries::first_file(&manifest)).ok_or(CannotRead)?;
    let project = modules::load_with_libraries(Path::new(&first), &Unsaved::new()).map_err(|_| CannotRead)?;
    if project.library_problem.is_some() {
        return Err(CannotRead);
    }
    // Only the ones that the project itself can import.
    let is_own = |module: &&Module| module.library.is_some_and(|library| project.words.values().any(|own| *own == Some(library)));
    let of_module = |module: &Module| {
        let files: Vec<&LoadedFile> = module.files.iter().map(|&file| &project.files[file]).collect();
        (module.shown().to_string(), page(module.shown(), &files))
    };
    Ok(project.modules.iter().filter(is_own).map(of_module).collect())
}

fn page(name: &str, files: &[&LoadedFile]) -> String {
    let abouts = files.iter().map(|file| comment_at_the_start(&file.source.src));
    let about = abouts.into_iter().find(|text| !text.is_empty()).unwrap_or_default();
    // A type has its methods below it, so everything without any comes first.
    let (mut plain, mut types) = (String::new(), String::new());
    let private = private_values(files);
    for file in files {
        let text = Text(file, &private);
        for item in &file.program.items {
            match item {
                Item::Const(c) if c.is_pub => plain.push_str(&entry("###", &c.name.name, &text.code(c.span), &text.comment(c.span))),
                Item::Fn(f) if f.is_pub => plain.push_str(&text.function(f, None)),
                Item::Struct(s) if s.is_pub => {
                    types.push_str(&entry("##", &s.name.name, &text.head(s.span), &text.comment(s.span)));
                    let fields = s.fields.iter().filter(|field| field.is_pub).map(whole);
                    types.push_str(&text.table("Field", fields));
                    types.extend(s.methods.iter().filter(|f| f.is_pub).map(|f| text.function(f, Some(&s.name.name))));
                }
                Item::Enum(e) if e.is_pub => {
                    types.push_str(&entry("##", &e.name.name, &text.head(e.span), &text.comment(e.span)));
                    types.push_str(&text.table("Variant", e.variants.iter().map(|variant| variant.span)));
                    types.extend(e.methods.iter().filter(|f| f.is_pub).map(|f| text.function(f, Some(&e.name.name))));
                }
                Item::Trait(t) if t.is_pub => {
                    types.push_str(&entry("##", &t.name.name, &text.head(t.span), &text.comment(t.span)));
                    types.extend(t.functions.iter().map(|f| text.function(f, Some(&t.name.name))));
                }
                _ => {}
            }
        }
    }
    let gap = if about.is_empty() { "" } else { "\n\n" };
    let page = format!("# {name}\n\n{about}{gap}## Reference\n\n{plain}{types}");
    // A library can't change the colours of the terminal or hide something, as in the messages of the compiler.
    page.chars().map(|c| if matches!(c, '\n' | '\t') { c.to_string() } else { shown(c) }).collect()
}

/// The values of the private constants in a module. Nobody else can look one up, so a default value shows what it is.
pub(super) fn private_values<'p>(files: &[&'p LoadedFile]) -> HashMap<&'p str, String> {
    let mut private = HashMap::new();
    for file in files {
        for item in &file.program.items {
            if let Item::Const(c) = item
                && let (false, Some(value)) = (c.is_pub, &c.value)
            {
                let shown = Text(file, &HashMap::new()).code(value.span);
                // `= PART * 2` stays right if `PART` is a sum.
                let is_sum = matches!(value.kind, ExprKind::Binary { .. });
                private.insert(c.name.name.as_str(), if is_sum { format!("({shown})") } else { shown });
            }
        }
    }
    private
}

fn entry(level: &str, name: &str, code: &str, about: &str) -> String {
    let gap = if about.is_empty() { "" } else { "\n\n" };
    format!("{level} {name}\n\n```api\n{code}\n```\n\n{about}{gap}")
}

/// The place of a field with its default value.
pub(super) fn whole(field: &Field) -> Span {
    field.default.as_ref().map_or(field.span, |value| field.span.merge(value.span))
}

/// The text of a file, for what stands at a place in the program, and the values of the private constants of its module.
pub(super) struct Text<'p>(pub &'p LoadedFile, pub &'p HashMap<&'p str, String>);

impl Text<'_> {
    fn function(&self, f: &FnDecl, owner: Option<&str>) -> String {
        let name = owner.map_or_else(|| f.name.name.clone(), |owner| format!("{owner}.{}", f.name.name));
        entry("###", &name, &self.head_of(f), &self.comment(f.span))
    }

    /// `fn paint(&self, text: &str) -> str`.
    pub fn head_of(&self, f: &FnDecl) -> String {
        self.code(Span::new(f.span.start, Text::end_of_head(f)))
    }

    /// Where the body of a function starts, or its end if it has none.
    pub fn end_of_head(f: &FnDecl) -> usize {
        if f.has_body() { f.body.span.start } else { f.span.end }
    }

    /// The code at a place in one line, without its `pub` and without comments. What is in quotes stays as it is.
    pub fn code(&self, span: Span) -> String {
        let code = &self.0.source.src[span.start - self.0.start..span.end - self.0.start];
        let (mut out, mut end, mut is_default) = (String::new(), 0, false);
        for Token { kind, span } in lex_with_recovery(code).0 {
            if matches!(kind, TokenKind::Newline | TokenKind::Eof) {
                continue;
            }
            let text = &code[span.start..span.end];
            match kind {
                _ if span.start == end => {}
                TokenKind::RParen | TokenKind::RBracket => out.truncate(out.trim_end_matches(',').len()),
                TokenKind::Comma => {}
                _ if out.is_empty() || out.ends_with(['(', '[']) => {}
                _ => out.push(' '),
            }
            if let (true, TokenKind::Ident(name)) = (std::mem::replace(&mut is_default, kind == TokenKind::Eq), &kind)
                && let Some(value) = self.1.get(name.as_str())
            {
                out.push_str(value);
                end = span.end;
                continue;
            }
            // Of a text over several lines, the first one is enough.
            let (first, rest) = text.split_once('\n').unwrap_or((text, ""));
            out.push_str(first.trim_end());
            out.push_str(if rest.is_empty() { "" } else { "..." });
            end = span.end;
        }
        let out = out.trim_end_matches(['{', ',', ' ']);
        out.strip_prefix("pub ").unwrap_or(out).to_string()
    }

    /// `struct Stack[T]`, without what is in it.
    pub fn head(&self, span: Span) -> String {
        let code = self.code(span);
        code.split('{').next().unwrap_or(&code).trim_end().to_string()
    }

    fn table(&self, title: &str, places: impl Iterator<Item = Span>) -> String {
        let cell = |text: String| text.replace('|', "\\|").replace('\n', " ");
        let rows: String = places.map(|at| format!("| `{}` | {} |\n", cell(self.code(at)), cell(self.comment(at)))).collect();
        if rows.is_empty() { rows } else { format!("| {title} | Meaning |\n| :--- | :--- |\n{rows}\n") }
    }

    /// The lines with `///` right above what starts at this place.
    pub fn comment_as_written(&self, span: Span) -> String {
        let above = &self.0.source.src[..span.start - self.0.start];
        let (above, same_line) = above.rsplit_once('\n').unwrap_or(("", above));
        // In `struct Point { x: int }`, the comment above belongs to the type and not to `x`.
        if !same_line.trim().is_empty() {
            return String::new();
        }
        let mut lines: Vec<&str> = above.lines().rev().map(str::trim).collect();
        lines.truncate(lines.iter().take_while(|line| line.starts_with("///")).count());
        let text = |line: &&str| {
            let line = line.trim_start_matches('/');
            line.strip_prefix(' ').unwrap_or(line).to_string()
        };
        lines.iter().rev().map(text).collect::<Vec<_>>().join("\n")
    }

    /// The same for a page with other entries. A heading in it would look like one of them, so it becomes bold.
    fn comment(&self, span: Span) -> String {
        let text = self.comment_as_written(span);
        let mut is_code = false;
        let lines = text.lines().map(|line| {
            is_code ^= line.starts_with("```");
            match line.trim_start_matches('#').strip_prefix(' ') {
                Some(title) if !is_code && line.starts_with('#') => format!("**{title}**"),
                _ => line.to_string(),
            }
        });
        let text = lines.collect::<Vec<_>>().join("\n");
        if is_code { text + "\n```" } else { text }
    }
}
