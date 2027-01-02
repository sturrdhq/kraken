//! Advice for a text that becomes a `Json` as it is: `let data: Json = body.copy()`. That is a JSON text with the letters of
//! `body`. Somebody who wanted to read the JSON in `body` needs `json.parse`.

use std::collections::HashMap;

use super::{Lint, Severity};
use crate::analysis::{Analysis, Symbol, Ty};
use crate::ast::{Expr, ExprKind, ImportKind, Item, Node, Program, StmtKind, TypeExpr, TypeKind, in_block};
use crate::checker::copied_by;
use crate::span::Span;

pub fn advice(program: &Program, analysis: &Analysis) -> Vec<Lint> {
    let names = Names::of(program, "Json");
    if names.is_empty() {
        return Vec::new();
    }
    let mut values: Vec<&Expr> = Vec::new();
    for item in &program.items {
        if let Item::Test(test) = item {
            in_block(&test.body, &mut |node| names.look(node, false, &mut values));
        }
        for function in item.functions() {
            let gives_json = function.return_type.as_ref().is_some_and(|ty| names.is_json(ty));
            let mut closures: Vec<Span> = Vec::new();
            let before = values.len();
            in_block(&function.body, &mut |node| {
                if let Node::Expr(Expr { kind: ExprKind::Closure(_), span }) = node {
                    closures.push(*span);
                }
                names.look(node, gives_json, &mut values);
            });
            // A `return` in there gives the value of the closure.
            let is_inside = |value: &Expr| closures.iter().any(|c| c.start <= value.span.start && value.span.end <= c.end);
            let of_function = values.split_off(before);
            values.extend(of_function.into_iter().filter(|value| !is_inside(value)));
        }
    }
    if values.is_empty() {
        return Vec::new();
    }
    let mut texts: HashMap<Span, &Symbol> = HashMap::new();
    for symbol in analysis.symbols.iter().filter(|s| s.file == 0 && s.kind.is_local() && is_text(&s.ty)) {
        texts.extend(symbol.uses.iter().map(|at| (*at, symbol)));
    }
    values.into_iter().filter_map(|value| found(value, &texts)).collect()
}

/// The names that the file has for a type of `std/json`, such as `Json`, and for `std/json` itself.
pub(super) struct Names<'a> {
    pub(super) of: &'a str,
    pub(super) types: Vec<&'a str>,
    pub(super) modules: Vec<&'a str>,
}

impl<'a> Names<'a> {
    pub(super) fn of(program: &'a Program, of: &'a str) -> Self {
        let mut names = Names { of, types: Vec::new(), modules: Vec::new() };
        for import in program.imports.iter().filter(|import| import.path.name == "std/json") {
            match &import.kind {
                ImportKind::Module { alias } => names.modules.push(alias.as_ref().map_or("json", |alias| &alias.name)),
                ImportKind::Names { names: all, .. } => {
                    names.types.extend(all.iter().filter(|name| name.name.name == of).map(|name| name.local().name.as_str()));
                }
            }
        }
        names
    }

    pub(super) fn is_empty(&self) -> bool { self.types.is_empty() && self.modules.is_empty() }

    fn is_json(&self, ty: &TypeExpr) -> bool {
        match &ty.kind {
            TypeKind::Named(name) => self.types.contains(&name.as_str()),
            TypeKind::Qualified { module, item } => {
                self.modules.contains(&module.name.as_str()) && matches!(&item.kind, TypeKind::Named(name) if name == self.of)
            }
            _ => false,
        }
    }

    /// Keeps a value that becomes a whole `Json`.
    fn look<'e>(&self, node: Node<'e>, gives_json: bool, values: &mut Vec<&'e Expr>) {
        let Node::Stmt(stmt) = node else { return };
        match &stmt.kind {
            StmtKind::Let { ty: Some(ty), value, .. } if self.is_json(ty) => values.push(value),
            StmtKind::Return(Some(value)) if gives_json => values.push(value),
            _ => {}
        }
    }
}

fn is_text(ty: &Ty) -> bool {
    match ty {
        Ty::Ref { inner, .. } => is_text(inner),
        ty => *ty == Ty::named("str"),
    }
}

/// The advice for a `value` that is only a variable with a text, or a copy of it.
fn found(value: &Expr, texts: &HashMap<Span, &Symbol>) -> Option<Lint> {
    let text = copied_by(value).unwrap_or(value);
    let ExprKind::Ident(name) = &text.kind else { return None };
    texts.get(&text.span)?;
    Some(Lint {
        rule: "json-of-text",
        severity: Severity::Warning,
        code: None,
        message: format!("this makes a JSON text with the letters of `{name}`. It doesn't read the JSON in `{name}`"),
        span: value.span,
        labels: Vec::new(),
        notes: Vec::new(),
        help: Some(format!("to read it, write `json.parse({name})`. If the text itself is right here, put `// lint: allow(json-of-text)` above this line")),
        fix: None,
        more: Vec::new(),
        unused: false,
    })
}

#[cfg(test)]
mod tests {
    use super::super::{check_project, fix_all};
    use crate::analysis::Analysis;
    use crate::modules::tests::project_in;

    fn places(body: &str) -> Vec<String> {
        let src = format!("import {{ Json }} from \"std/json\"\nimport \"std/json\"\n\n{body}");
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        let found = check_project(&project, &analysis).into_iter().filter(|l| l.rule == "json-of-text");
        found.map(|l| src[l.span.start..l.span.end].to_string()).collect()
    }

    #[test]
    fn a_whole_json_of_one_text_gets_advice() {
        let body = "fn of(body: &str) -> Json { return body.copy() }\n\
                    fn given(body: str) -> json.Json { return body }\n\
                    fn main() {\n    let text = str(\"[1]\")\n    let a: Json = text.copy()\n    let b: json.Json = text\n\
                    \x20   print(a, b, of(\"1\"), given(str(\"1\")))\n}\n";
        assert_eq!(places(body), ["body.copy()", "body", "text.copy()", "text"]);
    }

    #[test]
    fn a_text_inside_of_a_json_gets_none() {
        let body = "struct User { name: str }\n\
                    fn of(name: &str, user: &User) -> Json { return [\"name\": name.copy(), \"other\": user.name.copy()] }\n\
                    fn closure(t: &str) -> Json {\n    let all = [1].map(|_| {\n        return t.copy()\n    })\n    return [\"all\": all]\n}\n\
                    fn main() {\n    let n = 1\n    let a: Json = n\n    let b: Json = \"text\"\n    let c: Json = f\"{n}\"\n\
                    \x20   let d = str(\"x\")\n    let e: str = d.copy()\n    print(a, b, c, e, of(\"a\", &User(name: d)), closure(\"b\"))\n}\n";
        assert_eq!(places(body), [""; 0]);
    }

    #[test]
    fn a_finished_text_goes_to_the_new_function() {
        let fixed = |call: &str| {
            let src = format!("import {{ Response, Status }} from \"std/http\"\n\nfn f(text: &str, own: str) -> Response {{ return {call} }}\n");
            let checked = |text: &str| {
                let project = project_in(&format!("--- main.kr\n{text}"));
                let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
                Ok(check_project(&project, &analysis))
            };
            let fixed = fix_all(&src, checked).expect("parses").0;
            fixed.split_once("return ").expect("the same line").1.trim_end().trim_end_matches(" }").to_string()
        };
        assert_eq!(fixed("Response.json(Status.Ok, text)"), "Response.json_text(Status.Ok, text)");
        assert_eq!(fixed("Response.json(Status.Ok, &own)"), "Response.json_text(Status.Ok, &own)");
        assert_eq!(fixed("Response.json(Status.Ok, \"[1]\")"), "Response.json_text(Status.Ok, \"[1]\")");
        // Each branch would become a `Json` for itself, without any error.
        for text in [
            "own == text ? \"[1]\" : \"[]\"", "own == text ? text : \"[]\"", "own == text ? &own : \"[]\"",
            "if own == text { \"[1]\" } else if text == \"\" { text } else { \"[]\" }",
            "when own.len() { 1 { \"[1]\" } 2 { text } _ { \"[]\" } }",
            "own.strip_prefix(\"a\") else own == text ? \"[1]\" : \"[]\"",
        ] {
            assert_eq!(fixed(&format!("Response.json(Status.Ok, {text})")), format!("Response.json_text(Status.Ok, {text})"));
        }
        // These were no programs of an older version, so nobody knows what they should do.
        for text in ["own", "own == text ? text.copy() : str(\"[]\")", "own == text ? [1] : none", "own == text ? [text.copy()] : \"a\""] {
            assert_eq!(fixed(&format!("Response.json(Status.Ok, {text})")), format!("Response.json(Status.Ok, {text})"));
        }
    }

    #[test]
    fn a_json_is_compared_with_true() {
        let src = "import { Json } from \"std/json\"\n\nfn f(data: &Json, own: Json, on: bool) -> bool { return *data == true && own != false && on == true }\n";
        let project = project_in(&format!("--- main.kr\n{src}"));
        let analysis = Analysis::of_project(&project, &project.files[0].program, |f| f.module == 0);
        let found = check_project(&project, &analysis).into_iter().filter(|l| l.rule == "bool-compare");
        assert_eq!(found.map(|l| &src[l.span.start..l.span.end]).collect::<Vec<_>>(), ["on == true"]);
    }
}
