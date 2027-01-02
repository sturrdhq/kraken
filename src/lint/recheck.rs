//! Finds the errors in the opened file without checking the whole program each time.
//!
//! The compiler looks at one function after the other. It knows the others by their first line, so
//! what is in the body of an ordinary function makes no difference for the rest of the program. Only
//! a generic function is checked again for the types that it's used with. That is why this gives the
//! compiler a program where most bodies are empty.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::ast::{
    Block, EnumDecl, Expr, ExprKind, FnDecl, ImplDecl, ImportKind, Item, Literal, Program, Stmt,
    StmtKind, StructDecl, TestDecl,
};
use crate::lexer;
use crate::modules::{LoadedFile, Module, Project};
use crate::span::{Diagnostic, Span};
use crate::token::{Token, TokenKind};

/// What the last check found, for the next one.
#[derive(Debug)]
pub struct Checked {
    /// The opened one is the first.
    files: Vec<File>,
    /// The functions and tests of the opened file.
    functions: Vec<Function>,
    errors: Vec<Diagnostic>,
    /// If a function needs only these, nobody has to look at the code of generic functions again.
    versions: Versions,
}

/// A file as it was at the last check.
#[derive(Debug)]
struct File {
    path: PathBuf,
    src: String,
    start: usize,
    module: usize,
    /// The modules that it imports.
    imports: Vec<Option<usize>>,
}

impl File {
    fn is_like(&self, new: &LoadedFile) -> bool {
        self.path == new.path && self.module == new.module && self.imports == new.imports
    }
}

/// A function, a method or a test.
#[derive(Debug, Clone)]
struct Function {
    file: usize,
    /// Where it is in the items of the file. For a method, this is its type and the place in there.
    place: (usize, usize),
    /// The type of a method.
    owner: String,
    name: String,
    span: Span,
    body: Span,
    is_generic: bool,
}

/// The errors of the program, as far as they matter for the opened file. Nothing says which mistakes
/// other files have in the body of an ordinary function.
pub fn errors(project: &Project, earlier: Option<&Checked>) -> Checked {
    let functions = functions_of(project);
    let own: Vec<Function> = functions.iter().filter(|f| f.file == 0).cloned().collect();
    let found = earlier.and_then(|earlier| again(project, &functions, &own, earlier));
    let Found { errors, versions } = found.unwrap_or_else(|| {
        let all = (0..functions.len())
            .filter(|&i| functions[i].file == 0)
            .collect();
        let names = Names::new(project, &functions);
        let all = names.with_callers(&all);
        check_only(&names, &names.with_called(&all), Others::Empty)
    });
    let files = project.files.iter().map(|file| File {
        path: file.path.clone(),
        src: file.source.src.clone(),
        start: file.start,
        module: file.module,
        imports: file.imports.clone(),
    });
    Checked {
        files: files.collect(),
        functions: own,
        errors,
        versions,
    }
}

/// What one check found.
struct Found {
    errors: Vec<Diagnostic>,
    versions: Versions,
}

/// The versions of generic functions that were checked, such as `Stack[i64].push`, with the name of the
/// function: `push`.
type Versions = HashMap<String, String>;

impl Checked {
    pub fn errors(&self) -> &[Diagnostic] {
        &self.errors
    }
}

/// Checks only the functions that a change can matter for. This is `None` if that could be all of them.
fn again(
    project: &Project,
    functions: &[Function],
    own: &[Function],
    earlier: &Checked,
) -> Option<Found> {
    // An error about a type, such as `Big[int]`, is at its declaration. But it can come from a generic
    // function, and the quick check may leave out the code of that one.
    let is_in_function = |e: &Diagnostic| earlier.functions.iter().any(|f| has(f.span, e.span));
    let was_simple = |e: &Diagnostic| {
        let is_once = e.code.is_some_and(|code| ONCE.contains(&code));
        !is_once
            && e.origin.is_none()
            && e.span.start <= earlier.files[0].src.len()
            && is_in_function(e)
    };
    if !earlier.errors.iter().all(was_simple) {
        return None;
    }
    let moved = Moved::new(project, own, earlier)?;
    // The own functions are the first ones, so these are their places in both lists.
    let mut changed = moved.changed.clone();
    if !moved.renamed.is_empty() {
        let names = &moved.renamed;
        let mentions =
            |f: &Function| words(&project.files[f.file], f.body).any(|word| names.contains(word));
        // The compiler calls these by itself. Another file can also have a function that uses one of the
        // names, and the mistake would be here.
        let mut others = functions[own.len()..]
            .iter()
            .filter(|f| can_use_own(project, f));
        if HIDDEN.iter().any(|name| names.contains(*name)) || others.any(mentions) {
            return None;
        }
        // A message can mention a function that is only similar to what is written.
        let was_wrong = |i: &usize| {
            let old = moved.old_places.get(i).map(|&old| &earlier.functions[old]);
            old.is_some_and(|old| earlier.errors.iter().any(|error| has(old.span, error.span)))
        };
        changed.extend((0..own.len()).filter(|i| mentions(&own[*i]) || was_wrong(i)));
    }
    let mut versions = earlier.versions.clone();
    let mut found = Found {
        errors: Vec::new(),
        versions: Versions::new(),
    };
    if !changed.is_empty() || !moved.renamed.is_empty() || !earlier.errors.is_empty() {
        let names = Names::new(project, functions);
        let has_versions = |i: &usize| {
            earlier
                .versions
                .values()
                .any(|name| *name == functions[*i].name)
        };
        if changed
            .iter()
            .any(|i| functions[*i].is_generic && has_versions(i))
        {
            changed = names.with_callers(&changed);
            let again: HashSet<&str> = changed
                .iter()
                .map(|&i| functions[i].name.as_str())
                .collect();
            versions.retain(|_, name| !again.contains(name.as_str()));
        }
        found = check_only(&names, &changed, Others::Gone);
        if !found.errors.is_empty() {
            found = check_only(&names, &changed, Others::Empty);
        }
        let is_known = |(version, name): (&String, &String)| {
            versions.contains_key(version)
                || names
                    .generic
                    .get(name.as_str())
                    .is_some_and(|all| all.iter().all(|i| changed.contains(i)))
        };
        if !found.versions.iter().all(is_known) {
            found = check_only(&names, &names.with_called(&changed), Others::Empty);
        }
    }
    versions.extend(found.versions);
    let mut errors = found.errors;
    // Every error belongs to the function that it's in.
    for (new, old) in &moved.old_places {
        let old = &earlier.functions[*old];
        for error in earlier
            .errors
            .iter()
            .filter(|error| !changed.contains(new) && has(old.span, error.span))
        {
            let error = moved.error(error)?;
            if !errors.contains(&error) {
                errors.push(error);
            }
        }
    }
    in_order(&mut errors);
    Some(Found { errors, versions })
}

/// True if this function could call one of the opened file. Another module doesn't know their names, but
/// a generic function there can call the methods of a type that it's given.
fn can_use_own(project: &Project, function: &Function) -> bool {
    project.files[function.file].module == 0 || function.is_generic
}

/// A loop, `==` and the end of a block call these by themselves. The last one is what the compiler takes
/// for `sync.catch_panic` with a function that has no result.
const HIDDEN: [&str; 5] = ["next", "equals", "key", "close", "catch_panic_only"];

/// These are about a version of a generic function or type, such as `spawn1[&int]`. The compiler only
/// reports them at the first place that needs the version. Without that place, another one has it.
const ONCE: [&str; 4] = [
    "borrow-in-task",
    "borrow-in-catch",
    "borrow-out-of-lock",
    "endless-versions",
];

fn has(outer: Span, inner: Span) -> bool {
    outer.start <= inner.start && inner.end <= outer.end
}

/// The compiler goes through the functions in an order of its own.
fn in_order(errors: &mut [Diagnostic]) {
    errors.sort_by(|a, b| {
        let key = |e: &Diagnostic| (e.span.start, e.span.end);
        key(a).cmp(&key(b)).then_with(|| a.message.cmp(&b.message))
    });
}

/// Where everything is now that hasn't changed.
struct Moved {
    /// Parts of the old text with how far each one moved. A changed body is in none of them.
    parts: Vec<(Span, isize)>,
    /// The functions of the opened file that are new, or that have another first line or body.
    changed: HashSet<usize>,
    /// Where the other functions, and the ones with another body, were before.
    old_places: HashMap<usize, usize>,
    /// The names of functions that are new or gone, or that have another first line.
    renamed: HashSet<String>,
}

impl Moved {
    /// `None` if anything else than a function is different.
    fn new(project: &Project, own: &[Function], earlier: &Checked) -> Option<Moved> {
        let mut others = project.files.iter().zip(&earlier.files);
        if project.files.len() != earlier.files.len()
            || !others.clone().all(|(file, old)| old.is_like(file))
            || !others
                .clone()
                .skip(1)
                .all(|(file, old)| file.source.src == old.src)
        {
            return None;
        }
        let (file, old) = others.next()?;
        let (old_src, new_src) = (&old.src, &file.source.src);
        let mut parts = outside_moved(old_src, &earlier.functions, new_src, own)?;
        for (file, old) in others {
            let whole = Span::new(old.start, old.start + old.src.len());
            parts.push((whole, file.start as isize - old.start as isize));
        }
        // Two functions with the same name are a mistake, but there can be some.
        let mut left: HashMap<(&str, &str), Vec<usize>> = HashMap::new();
        for (i, f) in earlier.functions.iter().enumerate().rev() {
            left.entry((&f.owner, &f.name)).or_default().push(i);
        }
        let mut moved = Moved {
            parts,
            changed: HashSet::new(),
            old_places: HashMap::new(),
            renamed: HashSet::new(),
        };
        for (i, new) in own.iter().enumerate() {
            let place = left
                .get_mut(&(&new.owner[..], &new.name[..]))
                .and_then(Vec::pop);
            let same = place
                .map(|place| (place, &earlier.functions[place]))
                .filter(|(_, old)| {
                    old_src[old.span.start..old.body.start]
                        == new_src[new.span.start..new.body.start]
                });
            let Some((place, old)) = same else {
                moved.changed.insert(i);
                moved.renamed.insert(new.name.clone());
                continue;
            };
            moved.old_places.insert(i, place);
            let mut add = |old: Span, new: Span| {
                moved
                    .parts
                    .push((old, new.start as isize - old.start as isize))
            };
            add(Span::new(old.span.start, old.body.start), new.span);
            match old_src[old.body.start..old.body.end] == new_src[new.body.start..new.body.end] {
                true => add(old.body, new.body),
                false => _ = moved.changed.insert(i),
            }
        }
        let gone = left.into_values().flatten();
        moved
            .renamed
            .extend(gone.map(|i| earlier.functions[i].name.clone()));
        moved.parts.sort_by_key(|(old, _)| (old.start, old.end));
        Some(moved)
    }

    /// Where a place is now. Between two parts, the start of something belongs to the second one, and
    /// the end to the first one.
    fn position(&self, old: usize, is_end: bool) -> Option<usize> {
        let is_before = |part: &Span| {
            if is_end {
                part.start < old
            } else {
                part.start <= old
            }
        };
        let after = self.parts.partition_point(|(part, _)| is_before(part));
        // An empty part can start at the same place as the next one.
        let mut parts = self.parts[..after].iter().rev();
        let (_, by) = parts.find(|(part, _)| old <= part.end)?;
        old.checked_add_signed(*by)
    }

    fn span(&self, old: Span) -> Option<Span> {
        if old == Span::default() {
            return Some(old);
        }
        let start = self.position(old.start, false)?;
        match old.start == old.end {
            true => Some(Span::new(start, start)),
            false => Some(Span::new(start, self.position(old.end, true)?)),
        }
    }

    fn error(&self, old: &Diagnostic) -> Option<Diagnostic> {
        let mut new = old.clone();
        new.span = self.span(new.span)?;
        for label in &mut new.labels {
            label.span = self.span(label.span)?;
        }
        for (place, _) in &mut new.change {
            *place = self.span(*place)?;
        }
        Some(new)
    }
}

/// How far each word outside of the functions moved. `None` if they aren't the same words.
fn outside_moved(
    old_src: &str,
    old: &[Function],
    new_src: &str,
    new: &[Function],
) -> Option<Vec<(Span, isize)>> {
    let (old, new) = (outside(old_src, old)?, outside(new_src, new)?);
    let is_same = |(a, b): (&Token, &Token)| a.kind == b.kind;
    if old.len() != new.len() || !old.iter().zip(&new).all(is_same) {
        return None;
    }
    let tokens = old.iter().zip(&new);
    Some(
        tokens
            .map(|(a, b)| (a.span, b.span.start as isize - a.span.start as isize))
            .collect(),
    )
}

/// The tokens of a file that aren't in a function.
fn outside(src: &str, functions: &[Function]) -> Option<Vec<Token>> {
    let mut all: Vec<Token> = Vec::new();
    let mut end = 0;
    let after = Span::new(src.len(), src.len());
    for span in functions.iter().map(|f| f.span).chain([after]) {
        let tokens = lexer::lex(&src[end..span.start]).ok()?;
        // How many lines there are makes no difference.
        all.push(Token::new(TokenKind::Newline, Span::new(end, end)));
        all.extend(
            tokens
                .into_iter()
                .filter(|t| t.kind != TokenKind::Eof)
                .map(|t| Token::new(t.kind, t.span.moved(end))),
        );
        end = span.end;
    }
    all.dedup_by(|b, a| a.kind == TokenKind::Newline && b.kind == TokenKind::Newline);
    if all.last().is_some_and(|t| t.kind == TokenKind::Newline) {
        all.pop();
    }
    Some(all)
}

fn functions_of(project: &Project) -> Vec<Function> {
    let mut all = Vec::new();
    for (file, loaded) in project.files.iter().enumerate() {
        for (i, item) in loaded.program.items.iter().enumerate() {
            let (owner, is_type_generic) = match item {
                Item::Struct(s) => (&s.name.name[..], !s.type_params.is_empty()),
                Item::Enum(e) => (&e.name.name[..], !e.type_params.is_empty()),
                _ => ("", false),
            };
            if let Item::Test(t) = item
                && file == 0
            {
                all.push(Function {
                    file,
                    place: (i, 0),
                    // No type can have this name.
                    owner: "test".to_string(),
                    name: t.name.name.clone(),
                    span: t.span,
                    body: t.body.span,
                    is_generic: false,
                });
            }
            let functions = item.functions().iter().enumerate();
            all.extend(functions.map(|(j, f)| Function {
                file,
                place: (i, j),
                owner: owner.to_string(),
                name: f.name.name.clone(),
                span: f.span,
                body: f.body.span,
                is_generic: is_type_generic || !f.type_params.is_empty(),
            }));
        }
    }
    all
}

/// Everything that looks like a name in a part of a file.
fn words(file: &LoadedFile, part: Span) -> impl Iterator<Item = &str> {
    let text = &file.source.src[part.start - file.start..part.end - file.start];
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .collect::<HashSet<_>>()
        .into_iter()
}

/// The generic functions that a call by this name could mean.
struct Names<'a> {
    project: &'a Project,
    functions: &'a [Function],
    generic: HashMap<&'a str, Vec<usize>>,
    /// What a name after `as` stands for.
    aliases: HashMap<&'a str, Vec<&'a str>>,
    /// The generic functions that an import or a constant mentions.
    declared: HashSet<usize>,
}

impl<'a> Names<'a> {
    fn new(project: &'a Project, functions: &'a [Function]) -> Names<'a> {
        let mut generic: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, function) in functions.iter().enumerate().filter(|(_, f)| f.is_generic) {
            generic.entry(&function.name).or_default().push(i);
        }
        let mut aliases: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut mentioned: HashSet<&str> = HashSet::new();
        for file in &project.files {
            for item in &file.program.items {
                if let Item::Const(c) = item {
                    mentioned.extend(words(file, c.span));
                }
            }
        }
        for import in project.files.iter().flat_map(|f| &f.program.imports) {
            if let ImportKind::Names { names, .. } = &import.kind {
                for name in names {
                    mentioned.insert(&name.name.name);
                    if let Some(alias) = &name.alias {
                        aliases
                            .entry(&alias.name)
                            .or_default()
                            .push(&name.name.name);
                    }
                }
            }
        }
        let declared = mentioned
            .iter()
            .filter_map(|name| generic.get(name))
            .flatten()
            .copied()
            .collect();
        Names {
            project,
            functions,
            generic,
            aliases,
            declared,
        }
    }

    /// The generic functions that this one could call.
    fn called(&self, function: usize) -> Vec<usize> {
        let function = &self.functions[function];
        let words = words(&self.project.files[function.file], function.body).chain(HIDDEN);
        let named = |word| {
            let meant = self.aliases.get(word).into_iter().flatten().copied();
            let names = std::iter::once(word).chain(meant);
            names.filter_map(|name| self.generic.get(name)).flatten()
        };
        words.flat_map(named).copied().collect()
    }

    /// These functions and the generic ones that they need, also through others.
    fn with_called(&self, wanted: &HashSet<usize>) -> HashSet<usize> {
        let mut all = wanted.clone();
        let mut left: Vec<usize> = wanted.iter().copied().collect();
        while let Some(function) = left.pop() {
            left.extend(
                self.called(function)
                    .into_iter()
                    .filter(|&called| all.insert(called)),
            );
        }
        all
    }

    /// These functions, and the ones that use a generic one of them, also through others.
    fn with_callers(&self, wanted: &HashSet<usize>) -> HashSet<usize> {
        let mut all = wanted.clone();
        let mut used: HashSet<usize> = wanted
            .iter()
            .copied()
            .filter(|&i| self.functions[i].is_generic)
            .collect();
        if used.is_empty() {
            return all;
        }
        let others =
            (0..self.functions.len()).filter(|&i| can_use_own(self.project, &self.functions[i]));
        let calls: Vec<(usize, Vec<usize>)> = others.map(|i| (i, self.called(i))).collect();
        loop {
            let more = calls
                .iter()
                .filter(|(i, calls)| !used.contains(i) && calls.iter().any(|c| used.contains(c)));
            let more: Vec<usize> = more.map(|(i, _)| *i).collect();
            if more.is_empty() {
                break;
            }
            used.extend(more);
        }
        all.extend(used);
        all
    }
}

/// What a check does with the functions that it isn't about.
#[derive(Clone, Copy, PartialEq)]
enum Others {
    /// Their body is empty.
    Empty,
    /// Generic ones of other modules that nothing mentions aren't there at all.
    Gone,
}

/// Where a function is: its file and its place in there.
type Place = (usize, (usize, usize));

/// Checks a program where only these functions have a body.
fn check_only(names: &Names, wanted: &HashSet<usize>, others: Others) -> Found {
    let place = |i: usize| (names.functions[i].file, names.functions[i].place);
    let kept: HashSet<Place> = wanted.iter().map(|&i| place(i)).collect();
    let mut gone: HashSet<Place> = HashSet::new();
    if others == Others::Gone {
        let mut needed: HashSet<usize> = wanted.iter().flat_map(|&i| names.called(i)).collect();
        needed.extend(wanted.iter().chain(&names.declared));
        // What is wrong in the first line of a function is only found if it's there.
        let is_near = |i: usize| names.project.files[names.functions[i].file].module == 0;
        let generic = names.generic.values().flatten().filter(|i| !is_near(**i));
        gone.extend(generic.filter(|i| !needed.contains(i)).map(|&i| place(i)));
    }
    let (_, registry, mut errors) = without_bodies(names.project, &kept, &gone).check();
    in_order(&mut errors);
    // This has the types in every body that the compiler went through.
    let versions = registry.expr_types.into_keys().filter_map(|version| {
        let name = registry
            .written_from
            .get(&version)?
            .rsplit(['.', ':'])
            .next()?;
        Some((version, name.to_string()))
    });
    Found {
        errors,
        versions: versions.collect(),
    }
}

/// The program with a loop that never ends as the body of all functions that aren't kept. That fits
/// every result type.
fn without_bodies(project: &Project, kept: &HashSet<Place>, gone: &HashSet<Place>) -> Project {
    let empty = |span: Span| {
        let cond = Expr {
            kind: ExprKind::Literal(Literal::Bool(true)),
            span,
        };
        let body = Block {
            stmts: Vec::new(),
            span,
        };
        let forever = Stmt {
            kind: StmtKind::While { cond, body },
            span,
        };
        Block {
            stmts: vec![forever],
            span,
        }
    };
    let file = |(i, file): (usize, &LoadedFile)| {
        let item = |(j, item): (usize, &Item)| {
            // Copying a body that isn't needed takes longer than everything else here.
            let method = |(k, f): (usize, &FnDecl)| match kept.contains(&(i, (j, k))) {
                true => f.clone(),
                false => FnDecl {
                    is_pub: f.is_pub,
                    is_auto: f.is_auto,
                    name: f.name.clone(),
                    type_params: f.type_params.clone(),
                    type_limits: f.type_limits.clone(),
                    type_defaults: f.type_defaults.clone(),
                    owner: f.owner.clone(),
                    has_self: f.has_self,
                    params: f.params.clone(),
                    return_type: f.return_type.clone(),
                    return_from: f.return_from.clone(),
                    error_type: f.error_type.clone(),
                    error_from: f.error_from.clone(),
                    body: empty(f.body.span),
                    is_c: f.is_c,
                    span: f.span,
                },
            };
            let methods = || {
                let all = item.functions().iter().enumerate();
                all.filter(|(k, _)| !gone.contains(&(i, (j, *k))))
                    .map(method)
                    .collect()
            };
            Some(match item {
                Item::Fn(_) if gone.contains(&(i, (j, 0))) => return None,
                Item::Fn(f) => Item::Fn(method((0, f))),
                Item::Struct(s) => Item::Struct(StructDecl {
                    is_pub: s.is_pub,
                    name: s.name.clone(),
                    type_params: s.type_params.clone(),
                    type_limits: s.type_limits.clone(),
                    fields: s.fields.clone(),
                    methods: methods(),
                    span: s.span,
                    c: s.c.clone(),
                }),
                Item::Enum(e) => Item::Enum(EnumDecl {
                    is_pub: e.is_pub,
                    name: e.name.clone(),
                    type_params: e.type_params.clone(),
                    type_limits: e.type_limits.clone(),
                    variants: e.variants.clone(),
                    methods: methods(),
                    span: e.span,
                }),
                Item::Test(t) if !kept.contains(&(i, (j, 0))) => Item::Test(TestDecl {
                    name: t.name.clone(),
                    body: empty(t.body.span),
                    span: t.span,
                }),
                Item::Impl(i) => Item::Impl(ImplDecl {
                    of_trait: i.of_trait.clone(),
                    ty: i.ty.clone(),
                    type_params: i.type_params.clone(),
                    type_limits: i.type_limits.clone(),
                    functions: methods(),
                    has_self_type: i.has_self_type,
                    module: i.module.clone(),
                    span: i.span,
                }),
                Item::Test(_) | Item::Const(_) | Item::Extern(_) | Item::Trait(_) => item.clone(),
            })
        };
        LoadedFile {
            path: file.path.clone(),
            source: file.source.clone(),
            start: file.start,
            module: file.module,
            program: Program {
                imports: file.program.imports.clone(),
                items: file
                    .program
                    .items
                    .iter()
                    .enumerate()
                    .filter_map(item)
                    .collect(),
                lengths: Vec::new(),
                file_starts: Vec::new(),
                renamed: HashSet::new(),
                text_goes_to: Default::default(),
                left_out: HashSet::new(),
            },
            imports: file.imports.clone(),
            errors: Vec::new(),
        }
    };
    let module = |module: &Module| Module {
        path: module.path.clone(),
        files: module.files.clone(),
        library: module.library,
    };
    Project {
        top: project.top.clone(),
        files: project.files.iter().enumerate().map(file).collect(),
        modules: project.modules.iter().map(module).collect(),
        libraries: project.libraries.clone(),
        words: project.words.clone(),
        own_name: project.own_name.clone(),
        library_problem: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lsp::tests::programs_in;
    use crate::modules::{self, Unsaved};
    use crate::parser;

    type Files = Vec<(String, String)>;

    /// Generic functions of another module that call the methods of a type that they are given.
    const CALLS_BACK: &str = r#"
=== methods_for_another_module
--- main.kr
import "lib"

struct A {
    n: int

    pub fn go(&self) -> int { return self.n }

    pub fn name(&self) -> &str { return "a" }
}

struct B[T] {
    x: T

    pub fn go(&self) -> int { return 1 }

    pub fn name(&self) -> &str { return "b" }
}

fn main() {
    print(lib.run(A(n: 1)), lib.twice(&A(n: 2)))
    print(lib.run(B(x: 1)), lib.named(B(x: "a")))
}
--- lib.kr
pub fn run[T](x: T) -> int { return x.go() }

pub fn twice[T](x: &T) -> int { return x.go() + x.go() }

pub fn named[T](x: T) -> int {
    print(x.name())
    return run(x)
}

=== two_files_and_another_module
--- lib/a.kr
pub struct A[T] {
    x: T

    pub fn go(&self) -> int { return 1 }

    pub fn more(&self) -> int { return self.go() + 1 }
}
--- lib/b.kr
import { run, again } from "other"

pub fn first() -> int { return run(A(x: 1)) }

pub fn second() -> int { return again(A(x: "a")) }
--- main.kr
import "lib"

fn main() { print(lib.first(), lib.second()) }
--- other.kr
pub fn run[T](x: T) -> int { return x.go() }

pub fn again[T](x: T) -> int { return x.more() }
"#;

    /// Programs with and without mistakes, and with one file or more.
    fn programs() -> Vec<(String, Files)> {
        let one = [
            include_str!("../../tests/programs/methods_run.txt"),
            include_str!("../../tests/programs/generics_run.txt"),
            include_str!("../../tests/programs/functions_run.txt"),
            include_str!("../../tests/programs/closing_run.txt"),
            include_str!("../../tests/programs/lengths_run.txt"),
            include_str!("../../tests/programs/hashable_run.txt"),
            include_str!("../../tests/programs/hashable_refused.txt"),
            include_str!("../../tests/programs/equatable_run.txt"),
            include_str!("../../tests/programs/methods_refused.txt"),
            include_str!("../../tests/programs/generics_refused.txt"),
        ];
        let more = [
            include_str!("../../tests/programs/modules_run.txt"),
            include_str!("../../tests/programs/modules_refused.txt"),
            include_str!("../../tests/programs/lengths_refused.txt"),
            include_str!("../../tests/programs/loops_modules_run.txt"),
            include_str!("../../tests/programs/traits_modules_run.txt"),
            CALLS_BACK,
        ];
        let one = one.into_iter().flat_map(crate::checker::tests::programs);
        let one = one.map(|(name, src, _)| (name.to_string(), vec![("main.kr".to_string(), src)]));
        let more = more.into_iter().flat_map(programs_in);
        // Any file of a program can be the one that is open.
        let more = more.flat_map(|(name, files, _)| {
            let count = files.len();
            (0..count).map(move |i| {
                let mut files = files.clone();
                files.rotate_left(i);
                (name.clone(), files)
            })
        });
        one.chain(more)
            .filter(|(_, files)| is_program(&files[0].1))
            .collect()
    }

    fn is_program(src: &str) -> bool {
        lexer::lex(src).is_ok_and(|tokens| parser::parse(&tokens).is_ok())
    }

    fn load(files: &Files) -> Project {
        let path = |name: &str| PathBuf::from("/none").join(name);
        let texts: Unsaved = files
            .iter()
            .map(|(name, text)| (path(name), text.clone()))
            .collect();
        modules::load(&path(&files[0].0), &texts).expect("loads")
    }

    /// What the full check says, without the mistakes that have nothing to do with the first file.
    fn all_errors(project: &Project) -> Vec<Diagnostic> {
        let mut errors = project.check().2;
        errors.retain(|e| is_about_the_first(project, e));
        in_order(&mut errors);
        errors
    }

    fn is_about_the_first(project: &Project, error: &Diagnostic) -> bool {
        let is_here = |span: Span| span.start <= project.files[0].source.src.len();
        is_here(error.span) || error.origin.is_some_and(is_here)
    }

    /// A step of someone who types: a word goes away, comes twice, becomes another one, or gets
    /// something around it. A whole function can also go away or come twice.
    fn typed(src: &str, next: &mut dyn FnMut(usize) -> usize) -> Option<String> {
        if next(4) == 0 {
            let program = parser::parse(&lexer::lex(src).ok()?).ok()?;
            let functions: Vec<&FnDecl> = program.items.iter().flat_map(Item::functions).collect();
            let f = functions.get(next(functions.len()))?;
            let text = &src[f.span.start..f.span.end];
            let name = Span::new(
                f.name.span.start - f.span.start,
                f.name.span.end - f.span.start,
            );
            let new = match next(3) {
                0 => String::new(),
                1 => format!("{text}\n\n{text}"),
                _ => format!("{text}\n\n{}2{}", &text[..name.end], &text[name.end..]),
            };
            return Some(format!(
                "{}{new}{}",
                &src[..f.span.start],
                &src[f.span.end..]
            ))
            .filter(|new| is_program(new));
        }
        let tokens = lexer::lex(src).ok()?;
        let mut word = || tokens[next(tokens.len())].span;
        let (at, other) = (word(), word());
        let (word, other) = (&src[at.start..at.end], &src[other.start..other.end]);
        let new = match next(6) {
            0 if next(2) == 0 => format!("// Why.\n{word}"),
            0 => String::new(),
            1 => format!("{word} {word}"),
            2 => other.to_string(),
            3 => format!("{word}\n"),
            4 => format!("  {word} // Why.\n"),
            _ => format!("({word})"),
        };
        let new = format!("{}{new}{}", &src[..at.start], &src[at.end..]);
        is_program(&new).then_some(new)
    }

    /// Fails if this isn't what the full check finds. Returns how many errors there are.
    #[track_caller]
    fn compare(name: &str, project: &Project, found: &Checked) -> usize {
        let mut found = found.errors.clone();
        found.retain(|e| is_about_the_first(project, e));
        let text = &project.files[0].source.src;
        assert_eq!(found, all_errors(project), "{name}:\n{text}");
        found.len()
    }

    /// Goes from one program to the next, with the number of errors that each one has. A program is one
    /// file, or two files of the same module.
    #[track_caller]
    fn follow(name: &str, steps: &[(&[&str], usize)]) {
        // Two files in a folder of a program are one module.
        let paths = match steps[0].0.len() {
            1 => &["main.kr"][..],
            _ => &["lib/a.kr", "lib/b.kr", "main.kr"],
        };
        let steps = steps.iter().map(|(texts, wrong)| {
            let mut texts = texts.to_vec();
            texts.resize(paths.len(), "fn main() {}\n");
            (texts, *wrong)
        });
        follow_files(name, paths, &steps.collect::<Vec<_>>());
    }

    #[track_caller]
    fn follow_files(name: &str, paths: &[&str], steps: &[(Vec<&str>, usize)]) {
        let mut earlier = None;
        for (i, (texts, wrong)) in steps.iter().enumerate() {
            let files = paths.iter().zip(texts);
            let files = files
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect();
            let project = load(&files);
            let found = errors(&project, earlier.as_ref());
            assert_eq!(
                compare(name, &project, &found),
                *wrong,
                "{name}, step {i}: {:?}",
                found.errors
            );
            earlier = Some(found);
        }
    }

    #[test]
    fn what_a_change_can_matter_for() {
        let size = "fn size[T](x: T) -> usize { return x.len() }\n";
        let same = "fn size[T](x: T) -> usize { return 1 }\n";
        let main = |code: &str| format!("fn main() {{ {code} }}\n");
        let (text, number) = (main("print(size(\"a\"))"), main("print(size(1))"));
        follow(
            "a version that nobody needed before",
            &[
                (&[&format!("{size}{text}")], 0),
                (&[&format!("{size}{number}")], 1),
            ],
        );
        follow(
            "a version from before the generic function changed",
            &[
                (
                    &[&format!("{same}{}", main("print(size(\"a\"), size(1))"))],
                    0,
                ),
                (&[&format!("{same}{text}")], 0),
                (&[&format!("{size}{text}")], 0),
                (&[&format!("{size}{number}")], 1),
            ],
        );
        follow(
            "a generic function that was away for a while",
            &[
                (&[&format!("{same}{number}")], 0),
                (&[&main("print(1)")], 0),
                (&[&format!("{size}{}", main("print(1)"))], 0),
                (&[&format!("{size}{number}")], 1),
            ],
        );
        let sort = |name: &str| {
            let code = main(&format!("let mut xs = [2, 1]; collections.{name}(&mut xs)"));
            format!("import \"std/collections\"\n{code}")
        };
        follow(
            "a message with a name that is similar",
            &[
                (&[&sort("sort")], 0),
                (&[&sort("sotr")], 1),
                (&[&sort("sort")], 0),
            ],
        );
        follow(
            "a message with the name of a function that changed",
            &[
                (&["fn main() { helo() }\n"], 1),
                (&["fn hello() {}\nfn main() { helo() }\n"], 1),
                (&["fn hallo() {}\nfn main() { helo() }\n"], 1),
                (&["fn helo() {}\nfn main() { helo() }\n"], 0),
            ],
        );
        let count = "struct Count {\n    n: int\n";
        let next = "    fn next(&mut self) -> int? { return none }\n";
        let all = "}\nfn main() { for i in Count(n: 1) { print(i) } }\n";
        follow(
            "a loop without `next`",
            &[
                (&[&format!("{count}{next}{all}")], 0),
                (&[&format!("{count}{all}")], 1),
            ],
        );
        let part =
            |ty: &str| format!("fn part(x: {ty}) {{ print(x) }}\nfn run() {{ print(twice(1)) }}\n");
        let twice = "fn twice[T](x: T) -> T { part(x); return x }\n";
        follow(
            "another file with a generic function",
            &[(&[&part("int"), twice], 0), (&[&part("bool"), twice], 1)],
        );
        follow(
            "two tests with the same name",
            &[
                (&["test \"a\" {}\ntest \"b\" {}\nfn main() {}\n"], 0),
                (&["test \"b\" {}\ntest \"b\" {}\nfn main() {}\n"], 1),
                (&["test \"b\" {}\ntest \"a\" {}\nfn main() {}\n"], 0),
            ],
        );
        let f = "    fn f(&self) -> int { return self.x }\n";
        let types = |of_a: &str| {
            format!(
                "struct A {{\n    x: int\n{of_a}}}\nstruct B {{\n    y: int\n{f}}}\nfn main() {{}}\n"
            )
        };
        follow(
            "the same method in two types",
            &[(&[&types(f)], 1), (&[&types("")], 1)],
        );
        let calls = "fn run() { print(twice(1)) }\n";
        follow(
            "another file that changed",
            &[
                (&[calls, "fn twice[T](x: T) -> T { return x }\n"], 0),
                (
                    &[
                        calls,
                        "fn twice[T](x: T) -> T { print(x.len()); return x }\n",
                    ],
                    1,
                ),
            ],
        );
        follow(
            "another file that uses a generic function of this one",
            &[
                (&[same, "fn run() { print(size(1)) }\n"], 0),
                (&[size, "fn run() { print(size(1)) }\n"], 1),
            ],
        );
        follow(
            "a generic function that calls another one",
            &[
                (
                    &[&format!(
                        "{size}fn twice[T](x: T) {{ print(size(x)) }}\n{}",
                        main("print(1)")
                    )],
                    0,
                ),
                (
                    &[&format!(
                        "{size}fn twice[T](x: T) {{ print(size(x)) }}\n{}",
                        main("twice(1)")
                    )],
                    1,
                ),
            ],
        );
        let one = "struct One[T] {\n    x: T\n    fn next(&mut self) -> usize? { return self.x.len() }\n}\n";
        follow(
            "a loop that calls a generic `next`",
            &[
                (&[&format!("{one}{}", main("print(1)"))], 0),
                (
                    &[&format!("{one}{}", main("for i in One(x: 1) { print(i) }"))],
                    1,
                ),
            ],
        );
        let order = |code: &str| {
            let import = "import { is_sorted as rises } from \"std/collections\"\n";
            format!("{import}struct A {{ n: int }}\n{}", main(code))
        };
        follow(
            "a function of another module with a new name",
            &[
                (&[&order("print(1)")], 0),
                (&[&order("print(rises(&[A(n: 1)]))")], 1),
            ],
        );
        for (name, declared, count) in [
            (
                "a type that is too large",
                "struct Big[T] { xs: [T; 300000] }",
                1,
            ),
            ("a type without an end", "struct Big[T] { next: Big[T] }", 2),
        ] {
            for function in [
                "fn f[T]() -> int { let b: Big[int]? = none; return if b == none { 1 } else { 2 } }",
                "struct S[T] { x: T\n fn f(&self) -> int { let b: Big[int]? = none; return if b == none { 1 } else { 2 } } }",
            ] {
                let with = |code: &str| format!("{declared}\n{function}\n{}", main(code));
                let (one, two) = (with("print(1)"), with("print(2)"));
                let longer = format!("{one}\n");
                follow(
                    name,
                    &[(&[&one], count), (&[&longer], count), (&[&two], count)],
                );
            }
        }
        // Both functions call the same version, so the mistake is in both.
        let caught = |one: &str, two: &str| {
            let push = "fn push(xs: &mut [int]) { xs.push(1) }\nfn size(xs: &mut [int]) -> int { return xs.len() as int }\nfn first(xs: &mut [int]) -> &int { return &xs[0] }\nfn bad(xs: [int]) fails str { fail str(\"a\") }\n";
            let function =
                |name: &str, code: &str| format!("fn {name}() {{ let mut xs = [1]; {code} }}\n");
            format!(
                "import \"std/sync\"\n{push}{}{}",
                function("one", one),
                function("main", two)
            )
        };
        let fine = "xs.push(1); one()";
        // Nothing in the program has the name of the function that the second one really calls.
        let calls = [
            "one()",
            "sync.catch_panic(show, 1)",
            "sync.catch_panic(show, true)",
        ];
        let steps = calls.map(|code| {
            let code = caught("xs.push(1)", &format!("xs.push(1); {code}"));
            format!("{code}fn show(n: int) {{ print(n) }}\n")
        });
        follow(
            "a panic without a result",
            &[(&[&steps[0]], 0), (&[&steps[1]], 0), (&[&steps[2]], 1)],
        );
        for (name, wrong) in [
            ("a panic behind a `&mut`", "sync.catch_panic(push, &mut xs)"),
            (
                "the same with a result",
                "print(sync.catch_panic(size, &mut xs))",
            ),
            ("a panic or a failure", "sync.catch_panic(bad, xs)"),
            ("a pointer in a task", "sync.spawn1(push, &mut xs)"),
            ("a pointer in a lock", "let m = sync.mutex(&xs)"),
            (
                "a pointer out of a lock",
                "let m = sync.mutex(xs.copy()); m.with_lock(first)",
            ),
        ] {
            let count = |text: &str| {
                all_errors(&load(&vec![("main.kr".to_string(), text.to_string())])).len()
            };
            let steps = [
                caught(wrong, fine),
                caught(wrong, &format!("{fine}; {wrong}")),
                caught("xs.push(1)", &format!("{fine}; {wrong}")),
                caught("xs.push(1)", fine),
                caught(wrong, fine),
            ];
            assert_eq!([0, 3, 4].map(|i| count(&steps[i])), [1, 0, 1], "{name}");
            let steps: Vec<_> = steps
                .iter()
                .map(|text| ([&text[..]], count(text)))
                .collect();
            let steps: Vec<_> = steps
                .iter()
                .map(|(text, count)| (&text[..], *count))
                .collect();
            follow(name, &steps);
        }
        // The message points at the name of the field, and the space comes right after it.
        let field = |space: &str| {
            let code = main("print(A(name: 1).nam)");
            format!("struct A {{ name{space}: int }}\n{code}")
        };
        follow(
            "a space after a word",
            &[(&[&field("")], 1), (&[&field("  ")], 1)],
        );
    }

    /// A generic function of another module can call a method of a type that it's given.
    #[test]
    fn another_module_can_call_a_method() {
        let lib = "pub fn run[T](x: T) -> int { return x.go() }\n";
        let main = |go: &str| {
            let of_a = format!("struct A {{\n    n: int\n{go}}}\n");
            format!("import \"lib\"\n{of_a}fn main() {{ print(lib.run(A(n: 1))) }}\n")
        };
        let right = main("    pub fn go(&self) -> int { return self.n }\n");
        for (name, go) in [
            (
                "another result",
                "    pub fn go(&self) -> &str { return \"a\" }\n",
            ),
            ("no method", ""),
            ("not `pub`", "    fn go(&self) -> int { return self.n }\n"),
        ] {
            let wrong = main(go);
            let steps = [&right, &wrong, &right].map(|main| vec![&main[..], lib]);
            let steps: Vec<_> = steps.into_iter().zip([0, 1, 0]).collect();
            follow_files(name, &["main.kr", "lib.kr"], &steps);
        }
        let main = |body: &str| {
            let of_a =
                format!("struct A[T] {{\n    x: T\n    pub fn go(&self) -> int {{ {body} }}\n}}\n");
            format!("import \"lib\"\n{of_a}fn main() {{ print(lib.run(A(x: 1))) }}\n")
        };
        let (right, wrong) = (main("return 1"), main("return self.x.len() as int"));
        let steps = [&right, &wrong, &right].map(|main| vec![&main[..], lib]);
        let steps: Vec<_> = steps.into_iter().zip([0, 1, 0]).collect();
        follow_files("a generic method", &["main.kr", "lib.kr"], &steps);
        // Only the other file of the module says which `A` it is.
        let of_a = |body: &str| {
            format!("pub struct A[T] {{\n    x: T\n    pub fn go(&self) -> int {{ {body} }}\n}}\n")
        };
        let other = "import \"other\"\nfn first() -> int { return other.run(A(x: 1)) }\n";
        let (right, wrong) = (of_a("return 1"), of_a("return self.x.len() as int"));
        let texts = |a| vec![a, other, "fn main() {}\n", lib];
        follow_files(
            "a call in another file",
            &["lib/a.kr", "lib/b.kr", "main.kr", "other.kr"],
            &[(texts(&wrong), 1), (texts(&right), 0), (texts(&wrong), 1)],
        );
    }

    #[test]
    fn a_quick_check_finds_the_same() {
        // More steps and another start find more, but these run every time.
        let from_env = |name: &str, usual: usize| {
            std::env::var(name).map_or(usual, |n| n.parse().expect("a number"))
        };
        let (steps_each, mut seed) = (from_env("KRAKEN_STEPS", 5), from_env("KRAKEN_SEED", 11));
        let (mut steps, mut quick) = (0, 0);
        let mut next = |below: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) % below.max(1)
        };
        for (name, mut files) in programs() {
            let project = load(&files);
            let mut earlier = errors(&project, None);
            compare(&name, &project, &earlier);
            for _ in 0..steps_each {
                let Some(new) = (0..9).find_map(|_| typed(&files[0].1, &mut next)) else {
                    break;
                };
                let before = std::mem::replace(&mut files[0].1, new);
                let project = load(&files);
                let functions = functions_of(&project);
                let own: Vec<Function> =
                    functions.iter().filter(|f| f.file == 0).cloned().collect();
                quick += usize::from(again(&project, &functions, &own, &earlier).is_some());
                let found = errors(&project, Some(&earlier));
                // A program with too many mistakes says little.
                if compare(&name, &project, &found) < 3 {
                    earlier = found;
                } else {
                    files[0].1 = before;
                }
                steps += 1;
            }
        }
        assert!(quick * 3 > steps && steps > 100, "{quick} of {steps}");
    }
}
