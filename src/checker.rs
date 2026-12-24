use std::collections::{HashMap, HashSet};

use crate::ast::*;
use crate::span::{Diagnostic, Span};
use crate::types::{
    EnumDef, FloatType, FnSig, FromSource, IntType, MAX_ARRAY_BYTES, StructDef, Type, TypeRegistry,
    VariantDef,
};

/// Type-checks and safety-checks a parsed Kraken `Program`.
/// Returns the resolved `TypeRegistry` on success or all diagnostics on failure.
pub fn check(program: &Program) -> Result<TypeRegistry, Vec<Diagnostic>> {
    let (registry, diagnostics) = check_with_recovery(program);
    if diagnostics.is_empty() {
        Ok(registry)
    } else {
        Err(diagnostics)
    }
}

/// Checks a program and returns both the collected type registry and any diagnostics.
#[allow(dead_code)]
pub fn check_with_recovery(program: &Program) -> (TypeRegistry, Vec<Diagnostic>) {
    let mut checker = ProgramChecker::new();
    checker.check_program(program);
    (checker.registry, checker.diagnostics)
}

type VarId = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MoveState {
    Available,
    Moved(Span),
    ConditionallyMoved(Span),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BorrowEntry {
    target: VarId,
    mutable: bool,
    span: Span,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaceKind {
    DirectVar,
    ThroughField,
    ThroughIndex,
    ThroughArrayIndex,
    ThroughDeref,
}

#[derive(Debug, Clone)]
struct PlaceInfo {
    /// Root local/parameter variable for borrow-locking (`None` only for deref of an anonymous `&mut` temp).
    root: Option<VarId>,
    kind: PlaceKind,
    /// Whether mutating or taking `&mut` through this place is permitted.
    mutable: bool,
    /// Whether this place crossed an immutable `&T` pointer.
    through_immutable_ref: bool,
    /// Lifetime depth of the memory address of this place (for `&place` / `&mut place`).
    place_depth: usize,
    /// Invariant minimum target depth when writing through this place.
    write_depth: usize,
    /// Mutable variables whose contents are mutated when writing through this place.
    mut_targets: Vec<VarId>,
    /// Borrows held by map keys inside this place (`m[k].f`): the key is read again when the
    /// place is written, so it must stay alive until then.
    key_borrows: Vec<BorrowEntry>,
}

#[derive(Debug, Clone)]
struct ExprInfo {
    ty: Type,
    /// Read depth: shortest-lived borrow depth carried inside this value (`0` = static / caller / owned).
    value_depth: usize,
    /// Write depth: longest-lived target reachable through any `&mut` inside this value (`min` across branches).
    write_depth: usize,
    /// For `Type::Fallible`, error-channel lifetime and borrows metadata.
    err_depth: usize,
    err_borrows: Vec<BorrowEntry>,
    /// Root variables borrowed by this expression (propagated into local/returned borrow locks).
    borrowed_vars: Vec<BorrowEntry>,
    place: Option<PlaceInfo>,
    diverges: bool,
    /// For `&x`, how long the data `x` itself borrows lives. It can outlive `x`: a word taken from
    /// a parser's text is still good after the parser is gone.
    beyond_depth: Option<usize>,
}

impl ExprInfo {
    fn error() -> Self {
        Self {
            ty: Type::Error,
            value_depth: 0,
            write_depth: usize::MAX,
            err_depth: 0,
            err_borrows: Vec::new(),
            borrowed_vars: Vec::new(),
            place: None,
            diverges: false,
            beyond_depth: None,
        }
    }

    fn void() -> Self {
        Self {
            ty: Type::Void,
            ..Self::error()
        }
    }

    fn never() -> Self {
        Self {
            ty: Type::Never,
            diverges: true,
            ..Self::error()
        }
    }

    fn primitive(ty: Type) -> Self {
        Self {
            ty,
            ..Self::error()
        }
    }
}

#[derive(Debug, Clone)]
struct VarInfo {
    name: String,
    ty: Type,
    is_mut: bool,
    /// Lexical block depth where this variable's stack slot lives (`1` for parameters, `2+` for body/inner blocks).
    declared_depth: usize,
    /// Read depth: shortest-lived borrow depth carried inside this variable's value.
    value_depth: usize,
    /// Write depth: longest-lived target reachable through any `&mut` stored in this variable.
    write_depth: usize,
    move_state: MoveState,
    /// Active borrows held by this variable (released when this variable is no longer used).
    holds_borrows: Vec<BorrowEntry>,
    /// True if this variable has been shadowed or its branch scope ended.
    shadowed: bool,
}

#[derive(Debug, Clone, Copy)]
struct ScopedLock {
    depth: usize,
    entry: BorrowEntry,
    in_call: bool,
}

#[derive(Debug, Default)]
struct LoopFrame {
    break_states: Vec<Vec<VarInfo>>,
    continue_states: Vec<Vec<VarInfo>>,
}

#[derive(Clone, Copy)]
struct RemainingScope<'a> {
    block_depth: usize,
    remaining: &'a [Stmt],
    /// Present for loop bodies: any outer variable used anywhere in the loop stays live across iterations.
    loop_depth: Option<usize>,
    loop_stmts: Option<&'a [Stmt]>,
    loop_cond: Option<&'a Expr>,
}

struct ProgramChecker {
    registry: TypeRegistry,
    diagnostics: Vec<Diagnostic>,
}

impl ProgramChecker {
    fn new() -> Self {
        Self {
            registry: TypeRegistry::default(),
            diagnostics: Vec::new(),
        }
    }

    fn error(&mut self, msg: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(msg, span));
    }

    fn check_program(&mut self, program: &Program) {
        self.collect_type_names(program);
        self.resolve_declarations(program);
        self.resolve_from_clauses(program);
        self.registry.analyze_recursive_types();
        self.check_recursive_value_types(program);
        self.check_top_level_array_sizes(program);

        for f in program.items.iter().flat_map(Item::functions) {
            // Skip duplicate function definitions already reported.
            if let Some(sig) = self.registry.functions.get(&f.key())
                && sig.span != f.span
            {
                continue;
            }
            let mut fn_checker = FnChecker::new(&self.registry, f);
            fn_checker.check_body(&f.body);
            self.diagnostics.extend(fn_checker.diagnostics);
        }
    }

    fn is_builtin_type_name(name: &str) -> bool {
        IntType::from_name(name).is_some()
            || FloatType::from_name(name).is_some()
            || matches!(name, "char" | "bool" | "str" | "void")
    }

    fn collect_type_names(&mut self, program: &Program) {
        let mut seen_types: HashMap<String, Span> = HashMap::new();
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if Self::is_builtin_type_name(&s.name.name) {
                        self.error(
                            format!("cannot redefine built-in type `{}`", s.name.name),
                            s.name.span,
                        );
                        continue;
                    }
                    if seen_types.insert(s.name.name.clone(), s.name.span).is_some() {
                        self.error(format!("duplicate type `{}`", s.name.name), s.name.span);
                        continue;
                    }
                    self.registry.structs.insert(
                        s.name.name.clone(),
                        StructDef {
                            name: s.name.name.clone(),
                            fields: Vec::new(),
                            span: s.span,
                        },
                    );
                }
                Item::Enum(e) => {
                    if Self::is_builtin_type_name(&e.name.name) {
                        self.error(
                            format!("cannot redefine built-in type `{}`", e.name.name),
                            e.name.span,
                        );
                        continue;
                    }
                    if seen_types.insert(e.name.name.clone(), e.name.span).is_some() {
                        self.error(format!("duplicate type `{}`", e.name.name), e.name.span);
                        continue;
                    }
                    self.registry.enums.insert(
                        e.name.name.clone(),
                        EnumDef {
                            name: e.name.name.clone(),
                            variants: Vec::new(),
                            span: e.span,
                        },
                    );
                }
                Item::Fn(_) => {}
            }
        }
    }

    fn resolve_declarations(&mut self, program: &Program) {
        let mut seen_fns: HashSet<String> = HashSet::new();
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    // Never overwrite the original struct with a duplicate definition.
                    if self
                        .registry
                        .structs
                        .get(&s.name.name)
                        .is_none_or(|d| d.span != s.span)
                    {
                        continue;
                    }
                    let mut fields = Vec::new();
                    let mut field_names = HashSet::new();
                    for f in &s.fields {
                        if !field_names.insert(f.name.name.clone()) {
                            self.error(
                                format!(
                                    "duplicate field `{}` in struct `{}`",
                                    f.name.name, s.name.name
                                ),
                                f.name.span,
                            );
                        }
                        let ty = self.resolve_value_type(&f.ty);
                        fields.push((f.name.name.clone(), ty, f.span));
                    }
                    if let Some(def) = self.registry.structs.get_mut(&s.name.name) {
                        def.fields = fields;
                    }
                    for method in &s.methods {
                        self.declare_fn(method, &mut seen_fns);
                    }
                }
                Item::Enum(e) => {
                    if self
                        .registry
                        .enums
                        .get(&e.name.name)
                        .is_none_or(|d| d.span != e.span)
                    {
                        continue;
                    }
                    let mut variants = Vec::new();
                    let mut var_names = HashSet::new();
                    for v in &e.variants {
                        if !var_names.insert(v.name.name.clone()) {
                            self.error(
                                format!(
                                    "duplicate variant `{}` in enum `{}`",
                                    v.name.name, e.name.name
                                ),
                                v.name.span,
                            );
                        }
                        let mut vfields = Vec::new();
                        let mut vf_names = HashSet::new();
                        for vf in &v.fields {
                            if let Some(n) = &vf.name
                                && !vf_names.insert(n.name.clone())
                            {
                                self.error(
                                    format!(
                                        "duplicate field `{}` in variant `{}.{}`",
                                        n.name, e.name.name, v.name.name
                                    ),
                                    n.span,
                                );
                            }
                            let ty = self.resolve_value_type(&vf.ty);
                            vfields.push((vf.name.as_ref().map(|n| n.name.clone()), ty, vf.span));
                        }
                        variants.push(VariantDef {
                            name: v.name.name.clone(),
                            fields: vfields,
                            span: v.span,
                        });
                    }
                    if let Some(def) = self.registry.enums.get_mut(&e.name.name) {
                        def.variants = variants;
                    }
                    for method in &e.methods {
                        if var_names.contains(&method.name.name) {
                            self.error(
                                format!(
                                    "enum `{}` already has a variant named `{}`",
                                    e.name.name, method.name.name
                                ),
                                method.name.span,
                            );
                            continue;
                        }
                        self.declare_fn(method, &mut seen_fns);
                    }
                }
                Item::Fn(f) => self.declare_fn(f, &mut seen_fns),
            }
        }
    }

    /// Records the signature of a function or method.
    fn declare_fn(&mut self, f: &FnDecl, seen_fns: &mut HashSet<String>) {
        let key = f.key();
        if f.owner.is_none() && matches!(key.as_str(), "print" | "str" | "read_file") {
            self.error(
                format!("cannot redefine built-in function `{key}`"),
                f.name.span,
            );
            return;
        }
        if f.owner.is_some() && f.name.name == "copy" {
            self.error(
                "every type already has a built-in `.copy()`, so a method can't be called `copy`",
                f.name.span,
            );
            return;
        }
        if !seen_fns.insert(key.clone()) {
            self.error(format!("duplicate function `{key}`"), f.name.span);
            return;
        }
        if self.registry.structs.contains_key(&key) || self.registry.enums.contains_key(&key) {
            self.error(
                format!("function `{key}` conflicts with existing type `{key}`"),
                f.name.span,
            );
            return;
        }
        let mut params = Vec::new();
        let mut param_names = HashSet::new();
        for p in &f.params {
            if !param_names.insert(p.name.name.clone()) {
                self.error(
                    format!("duplicate parameter `{}` in function `{key}`", p.name.name),
                    p.name.span,
                );
            }
            let ty = self.resolve_value_type(&p.ty);
            params.push((p.name.name.clone(), ty, p.span));
        }
        let return_type = f
            .return_type
            .as_ref()
            .map(|t| self.resolve_return_type(t))
            .unwrap_or(Type::Void);
        let error_type = f.error_type.as_ref().map(|t| self.resolve_value_type(t));

        if key == "main" {
            if !params.is_empty() {
                self.error("`main` cannot take parameters", f.name.span);
            }
            if return_type != Type::Void && !return_type.is_error() {
                self.error(
                    format!("`main` must return `void`, found `{return_type}`"),
                    f.name.span,
                );
            }
            if error_type.is_some() {
                self.error("`main` cannot declare `fails`", f.name.span);
            }
        }

        self.registry.functions.insert(
            key.clone(),
            FnSig {
                name: key,
                has_self: f.has_self,
                param_from: vec![Vec::new(); params.len()],
                params,
                return_type,
                return_from: Vec::new(),
                error_type,
                error_from: Vec::new(),
                span: f.span,
            },
        );
    }

    /// Resolves every `from`, once the fields of all types are known.
    fn resolve_from_clauses(&mut self, program: &Program) {
        for f in program.items.iter().flat_map(Item::functions) {
            let key = f.key();
            let Some(mut sig) = self.registry.functions.get(&key).cloned() else {
                continue;
            };
            if sig.span != f.span {
                continue;
            }
            for (i, p) in f.params.iter().enumerate() {
                if p.from.is_empty() || sig.params[i].1.is_error() {
                    continue;
                }
                let stores = self.registry.mut_ref_inner_types(&sig.params[i].1);
                if stores.is_empty() {
                    self.error(
                        format!(
                            "`{}` isn't a `&mut`, so nothing can be stored in it: remove this `from`",
                            p.name.name
                        ),
                        p.from[0].span,
                    );
                    continue;
                }
                let label = format!("`{}`", p.name.name);
                sig.param_from[i] = self.resolve_from(&sig, &p.from, &stores, Some(i), &label);
            }
            if !sig.return_type.is_error() {
                let holder = [sig.return_type.clone()];
                let label = format!("a returned `{}`", sig.return_type);
                sig.return_from = self.resolve_from(&sig, &f.return_from, &holder, None, &label);
            }
            if let Some(err) = sig.error_type.clone()
                && !err.is_error()
            {
                let label = format!("a failed `{err}`");
                sig.error_from = self.resolve_from(&sig, &f.error_from, &[err], None, &label);
            }
            self.registry.functions.insert(key, sig);
        }
    }

    /// Resolves the sources of one `from`. `holders` are the types that would keep the borrow, and
    /// `target` is the parameter being stored into, if any.
    fn resolve_from(
        &mut self,
        sig: &FnSig,
        paths: &[FromPath],
        holders: &[Type],
        target: Option<usize>,
        label: &str,
    ) -> Vec<FromSource> {
        let mut out: Vec<FromSource> = Vec::new();
        for path in paths {
            let name = &path.param.name;
            let Some(param) = sig.params.iter().position(|(n, _, _)| n == name) else {
                self.error(
                    format!("function `{}` has no parameter `{name}`", sig.name),
                    path.param.span,
                );
                continue;
            };
            if target == Some(param) {
                self.error(
                    format!("`{name}` can always keep its own borrows: leave it out of this `from`"),
                    path.span,
                );
                continue;
            }
            let mut ty = sig.params[param].1.clone();
            let mut known = !ty.is_error();
            for field in &path.fields {
                if !known {
                    break;
                }
                let mut base = &ty;
                while let Type::Ref { inner, .. } = base {
                    base = inner;
                }
                let found = match base {
                    Type::Struct(s) => self.registry.structs.get(s).and_then(|def| {
                        let field = def.fields.iter().find(|(n, _, _)| *n == field.name);
                        field.map(|(_, fty, _)| fty.clone())
                    }),
                    _ => None,
                };
                match found {
                    Some(fty) => {
                        known = !fty.is_error();
                        ty = fty;
                    }
                    None => {
                        let message = format!("type `{ty}` has no field `{}`", field.name);
                        self.error(message, field.span);
                        known = false;
                    }
                }
            }
            if !known {
                continue;
            }
            let possible = holders
                .iter()
                .any(|holder| self.registry.output_can_borrow_from(holder, &ty));
            if !possible {
                self.error(
                    format!("{label} can't hold a borrow from `{path}`, which is `{ty}`"),
                    path.span,
                );
                continue;
            }
            let source = FromSource {
                param,
                fields: path.fields.iter().map(|f| f.name.clone()).collect(),
            };
            if out.contains(&source) {
                self.error(format!("`{path}` is listed twice"), path.span);
            } else {
                out.push(source);
            }
        }
        out
    }

    fn resolve_value_type(&mut self, te: &TypeExpr) -> Type {
        resolve_type_with_registry(&self.registry, te, false, &mut self.diagnostics)
    }

    fn resolve_return_type(&mut self, te: &TypeExpr) -> Type {
        resolve_type_with_registry(&self.registry, te, true, &mut self.diagnostics)
    }

    /// Deterministically rejects infinite-size recursive value types (cycles that do not pass
    /// through an optional `T?`, enum payload, `[T]`, `[K: V]`, or pointer) and uninhabited
    /// recursive types that have no finite base case.
    fn check_recursive_value_types(&mut self, program: &Program) {
        let mut infinite_types: HashSet<String> = HashSet::new();
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if self
                        .registry
                        .structs
                        .get(&s.name.name)
                        .is_none_or(|d| d.span != s.span)
                    {
                        continue;
                    }
                    let mut visited = HashSet::new();
                    if self.type_reaches_self_post_box(&s.name.name, &s.name.name, &mut visited) {
                        infinite_types.insert(s.name.name.clone());
                        self.error(
                            format!(
                                "recursive struct `{}` has infinite size (use `{}?`, `[{}]`, or an `enum` for indirection)",
                                s.name.name, s.name.name, s.name.name
                            ),
                            s.span,
                        );
                    }
                }
                Item::Enum(e) => {
                    if self
                        .registry
                        .enums
                        .get(&e.name.name)
                        .is_none_or(|d| d.span != e.span)
                    {
                        continue;
                    }
                    let mut visited = HashSet::new();
                    if self.type_reaches_self_post_box(&e.name.name, &e.name.name, &mut visited) {
                        infinite_types.insert(e.name.name.clone());
                        self.error(
                            format!(
                                "recursive enum `{}` has infinite size (use `{}?` or `[{}]` for indirection)",
                                e.name.name, e.name.name, e.name.name
                            ),
                            e.span,
                        );
                    }
                }
                Item::Fn(_) => {}
            }
        }

        let constructible = self.registry.constructible_named_types();
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if self
                        .registry
                        .structs
                        .get(&s.name.name)
                        .is_none_or(|d| d.span != s.span)
                        || constructible.contains(&s.name.name)
                        || infinite_types.contains(&s.name.name)
                        || self.type_reaches_any_inline(&s.name.name, &infinite_types)
                    {
                        continue;
                    }
                    self.error(
                        format!(
                            "recursive struct `{}` cannot be constructed (no base case)",
                            s.name.name
                        ),
                        s.span,
                    );
                }
                Item::Enum(e) => {
                    if self
                        .registry
                        .enums
                        .get(&e.name.name)
                        .is_none_or(|d| d.span != e.span)
                        || constructible.contains(&e.name.name)
                        || infinite_types.contains(&e.name.name)
                        || self.type_reaches_any_inline(&e.name.name, &infinite_types)
                    {
                        continue;
                    }
                    self.error(
                        format!(
                            "recursive enum `{}` cannot be constructed (no base case)",
                            e.name.name
                        ),
                        e.span,
                    );
                }
                Item::Fn(_) => {}
            }
        }
    }

    fn type_reaches_self_post_box(
        &self,
        cur: &str,
        target: &str,
        visited: &mut HashSet<String>,
    ) -> bool {
        let mut children = Vec::new();
        if let Some(s) = self.registry.structs.get(cur) {
            for (_, fty, _) in &s.fields {
                self.registry.collect_post_box_inline_deps(fty, &mut children);
            }
        } else if let Some(e) = self.registry.enums.get(cur) {
            for v in &e.variants {
                for (_, fty, _) in &v.fields {
                    if !self.registry.is_boxed_enum_field(cur, fty) {
                        self.registry.collect_post_box_inline_deps(fty, &mut children);
                    }
                }
            }
        }
        for child in children {
            if child == target {
                return true;
            }
            if visited.insert(child.clone())
                && self.type_reaches_self_post_box(&child, target, visited)
            {
                return true;
            }
        }
        false
    }

    fn type_reaches_any_inline(&self, start: &str, targets: &HashSet<String>) -> bool {
        if targets.is_empty() {
            return false;
        }
        let mut visited = HashSet::new();
        let mut stack = vec![start.to_string()];
        while let Some(cur) = stack.pop() {
            let mut children = Vec::new();
            if let Some(s) = self.registry.structs.get(&cur) {
                for (_, fty, _) in &s.fields {
                    self.registry.collect_post_box_inline_deps(fty, &mut children);
                }
            } else if let Some(e) = self.registry.enums.get(&cur) {
                for v in &e.variants {
                    for (_, fty, _) in &v.fields {
                        self.registry.collect_post_box_inline_deps(fty, &mut children);
                    }
                }
            }
            for child in children {
                if targets.contains(&child) {
                    return true;
                }
                if visited.insert(child.clone()) {
                    stack.push(child);
                }
            }
        }
        false
    }

    fn check_top_level_array_sizes(&mut self, program: &Program) {
        for item in &program.items {
            match item {
                Item::Struct(s) => {
                    if let Some(def) = self.registry.structs.get(&s.name.name).cloned()
                        && def.span == s.span
                    {
                        let before = self.diagnostics.len();
                        for (_, fty, fspan) in &def.fields {
                            check_array_size_limits(&self.registry, fty, *fspan, &mut self.diagnostics);
                        }
                        if self.diagnostics.len() == before {
                            match self.registry.estimated_type_size(&Type::Struct(s.name.name.clone())) {
                                None => {
                                    self.error(
                                        format!(
                                            "struct `{}` overflows maximum stack size (use dynamic lists `[T]` or pointers for large fields)",
                                            s.name.name
                                        ),
                                        s.span,
                                    );
                                }
                                Some(bytes) if bytes > MAX_ARRAY_BYTES => {
                                    self.error(
                                        format!(
                                            "struct `{}` is too large for the stack ({bytes} bytes; maximum is {MAX_ARRAY_BYTES} bytes; use dynamic lists `[T]` or pointers for large fields)",
                                            s.name.name
                                        ),
                                        s.span,
                                    );
                                }
                                Some(_) => {}
                            }
                        }
                    }
                }
                Item::Enum(e) => {
                    if let Some(def) = self.registry.enums.get(&e.name.name).cloned()
                        && def.span == e.span
                    {
                        let before = self.diagnostics.len();
                        for v in &def.variants {
                            for (_, fty, fspan) in &v.fields {
                                check_array_size_limits(&self.registry, fty, *fspan, &mut self.diagnostics);
                            }
                        }
                        if self.diagnostics.len() == before {
                            match self.registry.estimated_type_size(&Type::Enum(e.name.name.clone())) {
                                None => {
                                    self.error(
                                        format!(
                                            "enum `{}` overflows maximum stack size (use dynamic lists `[T]` or pointers for large variants)",
                                            e.name.name
                                        ),
                                        e.span,
                                    );
                                }
                                Some(bytes) if bytes > MAX_ARRAY_BYTES => {
                                    self.error(
                                        format!(
                                            "enum `{}` is too large for the stack ({bytes} bytes; maximum is {MAX_ARRAY_BYTES} bytes; use dynamic lists `[T]` or pointers for large variants)",
                                            e.name.name
                                        ),
                                        e.span,
                                    );
                                }
                                Some(_) => {}
                            }
                        }
                    }
                }
                Item::Fn(_) => {}
            }
        }
        for f in program.items.iter().flat_map(Item::functions) {
            if let Some(sig) = self.registry.functions.get(&f.key()).cloned()
                && sig.span == f.span
            {
                for (_, pty, pspan) in &sig.params {
                    check_array_size_limits(&self.registry, pty, *pspan, &mut self.diagnostics);
                }
                if let Some(rt) = &f.return_type {
                    check_array_size_limits(
                        &self.registry,
                        &sig.return_type,
                        rt.span,
                        &mut self.diagnostics,
                    );
                }
                if let (Some(et_ast), Some(et)) = (&f.error_type, &sig.error_type) {
                    check_array_size_limits(&self.registry, et, et_ast.span, &mut self.diagnostics);
                }
            }
        }
    }
}

fn check_array_size_limits(
    registry: &TypeRegistry,
    ty: &Type,
    span: Span,
    diagnostics: &mut Vec<Diagnostic>,
) {
    match ty {
        Type::Array(inner, len) => {
            if *len > 0 {
                match registry.estimated_type_size(ty) {
                    None => {
                        diagnostics.push(Diagnostic::error(
                            format!(
                                "fixed array type `[{inner}; {len}]` overflows maximum stack size (use a dynamic list `[{inner}]` instead)"
                            ),
                            span,
                        ));
                        return;
                    }
                    Some(bytes) if bytes > MAX_ARRAY_BYTES => {
                        diagnostics.push(Diagnostic::error(
                            format!(
                                "fixed array type `[{inner}; {len}]` is too large for the stack ({bytes} bytes; maximum is {MAX_ARRAY_BYTES} bytes; use a dynamic list `[{inner}]` instead)"
                            ),
                            span,
                        ));
                        return;
                    }
                    Some(_) => {}
                }
            }
            check_array_size_limits(registry, inner, span, diagnostics);
        }
        Type::List(inner) | Type::Optional(inner) | Type::Ref { inner, .. } => {
            check_array_size_limits(registry, inner, span, diagnostics);
        }
        Type::Map(k, v) => {
            check_array_size_limits(registry, k, span, diagnostics);
            check_array_size_limits(registry, v, span, diagnostics);
        }
        Type::Fallible { ok, err } => {
            check_array_size_limits(registry, ok, span, diagnostics);
            check_array_size_limits(registry, err, span, diagnostics);
        }
        _ => {}
    }
}

fn resolve_type_with_registry(
    registry: &TypeRegistry,
    te: &TypeExpr,
    allow_void: bool,
    diagnostics: &mut Vec<Diagnostic>,
) -> Type {
    match &te.kind {
        TypeKind::Named(name) => {
            if let Some(it) = IntType::from_name(name) {
                Type::Int(it)
            } else if let Some(ft) = FloatType::from_name(name) {
                Type::Float(ft)
            } else if name == "char" {
                Type::Char
            } else if name == "bool" {
                Type::Bool
            } else if name == "str" {
                Type::Str
            } else if name == "void" {
                if allow_void {
                    Type::Void
                } else {
                    diagnostics.push(Diagnostic::error(
                        "`void` cannot be used as a value type",
                        te.span,
                    ));
                    Type::Error
                }
            } else if registry.structs.contains_key(name) {
                Type::Struct(name.clone())
            } else if registry.enums.contains_key(name) {
                Type::Enum(name.clone())
            } else {
                diagnostics.push(Diagnostic::error(
                    format!("unknown type `{name}`"),
                    te.span,
                ));
                Type::Error
            }
        }
        TypeKind::List(inner) => Type::List(Box::new(resolve_type_with_registry(
            registry,
            inner,
            false,
            diagnostics,
        ))),
        TypeKind::Array { elem, len } => Type::Array(
            Box::new(resolve_type_with_registry(registry, elem, false, diagnostics)),
            *len,
        ),
        TypeKind::Map(k, v) => {
            let kt = resolve_type_with_registry(registry, k, false, diagnostics);
            if !kt.is_valid_map_key() {
                diagnostics.push(Diagnostic::error(
                    format!(
                        "type `{kt}` cannot be used as a map key (use an integer, `bool`, `char`, `str`, or `&str`)"
                    ),
                    k.span,
                ));
            }
            let vt = resolve_type_with_registry(registry, v, false, diagnostics);
            Type::Map(Box::new(kt), Box::new(vt))
        }
        TypeKind::Ref { mutable, inner } => {
            let resolved = resolve_type_with_registry(registry, inner, false, diagnostics);
            Type::make_ref(*mutable, resolved)
        }
        TypeKind::Optional(inner) => Type::Optional(Box::new(resolve_type_with_registry(
            registry,
            inner,
            false,
            diagnostics,
        ))),
    }
}

// =============================================================================
// Per-function type, ownership, borrow-lock, and block-depth lifetime checker
// =============================================================================

struct FnChecker<'a> {
    registry: &'a TypeRegistry,
    fn_name: String,
    /// The signature being checked. Missing only when its declaration was already rejected.
    sig: Option<FnSig>,
    return_type: Type,
    error_type: Option<Type>,
    diagnostics: Vec<Diagnostic>,

    /// Append-only table of all variables declared in this function, indexed by `VarId`.
    vars: Vec<VarInfo>,
    /// Stack of lexical scopes mapping variable name -> `VarId`.
    scopes: Vec<HashMap<String, VarId>>,
    /// Active lexical block depth (`1` = params frame, `2` = fn body, `3+` = nested blocks).
    block_depth: usize,
    /// Recorded `break` and `continue` states for active loops.
    loop_frames: Vec<LoopFrame>,
    /// Temporary locks held by `for` loops, multi-arg calls, and two-phase mutations.
    scoped_locks: Vec<ScopedLock>,
    /// Stack of remaining statements in active enclosing blocks for exact NLL last-use checking.
    remaining_scopes: Vec<RemainingScope<'a>>,
    /// A hidden variable that stands for the caller's data. It holds every borrow stored through a
    /// `&mut` parameter, because the caller can still use those after this function returns.
    caller_var: VarId,
    /// One hidden variable per parameter, in order, right after the parameters. Each stands for the
    /// caller's data that the parameter points at, so a borrow can be traced back to where it came
    /// from and compared with `from`. They never lock anything.
    stand_ins: std::ops::Range<VarId>,
    /// When re-checking an enclosing loop (pass >= 1), stores the var-table cutoff of that loop
    /// so nested loops only re-iterate if they modify outer variables.
    recheck_outer_limit: Option<usize>,
}

impl<'a> FnChecker<'a> {
    fn new(registry: &'a TypeRegistry, decl: &FnDecl) -> Self {
        let mut dummy_diags = Vec::new();
        let return_type = decl
            .return_type
            .as_ref()
            .map(|t| resolve_type_with_registry(registry, t, true, &mut dummy_diags))
            .unwrap_or(Type::Void);
        let error_type = decl
            .error_type
            .as_ref()
            .map(|t| resolve_type_with_registry(registry, t, false, &mut dummy_diags));

        let mut checker = Self {
            registry,
            fn_name: decl.key(),
            sig: registry.functions.get(&decl.key()).cloned(),
            return_type,
            error_type,
            diagnostics: Vec::new(),
            vars: Vec::new(),
            scopes: vec![HashMap::new()],
            block_depth: 1,
            loop_frames: Vec::new(),
            scoped_locks: Vec::new(),
            remaining_scopes: Vec::new(),
            recheck_outer_limit: None,
            caller_var: 0,
            stand_ins: decl.params.len()..2 * decl.params.len(),
        };

        // Parameters live on the function's stack frame (`declared_depth = 1`),
        // while any borrows/pointers inside them point to caller data (`value_depth = 0`, `write_depth = 0`).
        for p in &decl.params {
            let mut p_diags = Vec::new();
            let ty = resolve_type_with_registry(registry, &p.ty, false, &mut p_diags);
            let id = checker.vars.len();
            let mut holds_borrows = Vec::new();
            if registry.contains_borrow(&ty) {
                holds_borrows.push(BorrowEntry {
                    target: checker.stand_ins.start + id,
                    mutable: !registry.mut_ref_inner_types(&ty).is_empty(),
                    span: p.span,
                });
            }
            checker.vars.push(VarInfo {
                name: p.name.name.clone(),
                ty,
                is_mut: false,
                declared_depth: 1,
                value_depth: 0,
                write_depth: 0,
                move_state: MoveState::Available,
                holds_borrows,
                shadowed: false,
            });
            checker.scopes[0].insert(p.name.name.clone(), id);
        }
        for id in 0..decl.params.len() {
            let mut stand_in = checker.vars[id].clone();
            stand_in.declared_depth = 0;
            stand_in.holds_borrows = Vec::new();
            checker.vars.push(stand_in);
        }

        checker.caller_var = checker.vars.len();
        checker.vars.push(VarInfo {
            name: "the caller's data".to_string(),
            ty: Type::Void,
            is_mut: false,
            declared_depth: 0,
            value_depth: 0,
            write_depth: 0,
            move_state: MoveState::Available,
            holds_borrows: Vec::new(),
            shadowed: false,
        });

        checker
    }

    fn error(&mut self, msg: impl Into<String>, span: Span) {
        let message = msg.into();
        // Avoid duplicating the exact same diagnostic on loop fixed-point re-checks.
        if self
            .diagnostics
            .iter()
            .any(|d| d.span == span && d.message == message)
        {
            return;
        }
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    fn resolve_value_type(&mut self, te: &TypeExpr) -> Type {
        let ty = resolve_type_with_registry(self.registry, te, false, &mut self.diagnostics);
        check_array_size_limits(self.registry, &ty, te.span, &mut self.diagnostics);
        ty
    }

    fn lookup_var(&self, name: &str) -> Option<VarId> {
        for scope in self.scopes.iter().rev() {
            if let Some(&id) = scope.get(name) {
                return Some(id);
            }
        }
        None
    }

    fn define_var(
        &mut self,
        name: String,
        ty: Type,
        is_mut: bool,
        value_depth: usize,
        write_depth: usize,
        holds_borrows: Vec<BorrowEntry>,
    ) -> VarId {
        if let Some(old_id) = self.lookup_var(&name)
            && self.vars[old_id].declared_depth == self.block_depth
        {
            self.vars[old_id].shadowed = true;
            self.vars[old_id].holds_borrows.clear();
        }
        let id = self.vars.len();
        self.vars.push(VarInfo {
            name: name.clone(),
            ty,
            is_mut,
            declared_depth: self.block_depth,
            value_depth,
            write_depth,
            move_state: MoveState::Available,
            holds_borrows,
            shadowed: false,
        });
        self.scopes.last_mut().unwrap().insert(name, id);
        id
    }

    fn push_scope(&mut self) {
        self.block_depth += 1;
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        let leaving_depth = self.block_depth;
        if let Some(scope) = self.scopes.pop() {
            for id in scope.values() {
                if let Some(v) = self.vars.get_mut(*id) {
                    v.holds_borrows.clear();
                    v.shadowed = true;
                }
            }
        }
        self.scoped_locks.retain(|l| l.depth < leaving_depth);
        self.block_depth = self.block_depth.saturating_sub(1);
    }

    /// Releases locks held by any local borrow variable that is never referenced again
    /// in any remaining statement (or enclosing loop body if declared outside the loop).
    fn release_dead_borrows(&mut self) {
        let active_var_ids: Vec<VarId> = (0..self.vars.len())
            .filter(|&id| !self.vars[id].holds_borrows.is_empty())
            .collect();

        for id in active_var_ids {
            if self.vars[id].shadowed {
                self.vars[id].holds_borrows.clear();
                continue;
            }
            if !self.is_var_live_after_current(id) {
                self.vars[id].holds_borrows.clear();
            }
        }
    }

    /// Keeps `borrows` locked until the function ends, because they were stored in the caller's data.
    fn keep_borrows_for_caller(&mut self, borrows: &[BorrowEntry]) {
        let held = &mut self.vars[self.caller_var].holds_borrows;
        for b in borrows {
            if !held.iter().any(|h| h.target == b.target && h.mutable == b.mutable) {
                held.push(*b);
            }
        }
    }

    /// The parameter a hidden stand-in belongs to (`None` for every other variable).
    fn stand_in_param(&self, id: VarId) -> Option<usize> {
        self.stand_ins.contains(&id).then(|| id - self.stand_ins.start)
    }

    /// Rejects storing a borrow from one parameter in another unless the signature says so.
    fn check_store_in_param(&mut self, target: usize, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        let (name, ty, _) = &sig.params[target];
        let stores = self.registry.mut_ref_inner_types(ty);
        for b in borrows {
            let Some(source) = self.stand_in_param(b.target) else {
                continue;
            };
            let (source_name, source_ty, _) = &sig.params[source];
            let allowed = source == target
                || sig.param_from[target].iter().any(|f| f.param == source)
                || !stores
                    .iter()
                    .any(|u| self.registry.output_can_borrow_from(u, source_ty));
            if !allowed {
                let written = match (name.as_str(), sig.has_self && target == 0) {
                    (_, true) if matches!(ty, Type::Ref { .. }) => "&mut self".to_string(),
                    (_, true) => "self".to_string(),
                    _ => format!("{name}: {ty}"),
                };
                let mut sources: Vec<&str> = sig.param_from[target]
                    .iter()
                    .map(|f| sig.params[f.param].0.as_str())
                    .collect();
                sources.push(source_name);
                self.error(
                    format!(
                        "this stores a borrow from `{source_name}` in `{name}`, so the signature has to say so: `{written} from {}`",
                        sources.join(", ")
                    ),
                    span,
                );
                return;
            }
        }
    }

    /// Rejects returning (or failing with) a borrow from a parameter the signature doesn't allow.
    fn check_result_sources(&mut self, is_error: bool, borrows: &[BorrowEntry], span: Span) {
        let Some(sig) = self.sig.clone() else {
            return;
        };
        let (written, ty, verb, before) = if is_error {
            let Some(ty) = &sig.error_type else {
                return;
            };
            (&sig.error_from, ty, "fail with", "fails")
        } else {
            (&sig.return_from, &sig.return_type, "return", "->")
        };
        let allowed = sig.result_sources(written);
        let mut used: Vec<usize> = borrows
            .iter()
            .filter_map(|b| self.stand_in_param(b.target))
            .filter(|&i| self.registry.output_can_borrow_from(ty, &sig.params[i].1))
            .collect();
        used.sort_unstable();
        used.dedup();
        let name = |i: usize| sig.params[i].0.as_str();
        let Some(&bad) = used
            .iter()
            .find(|&&i| !allowed.iter().any(|f| f.param == i))
        else {
            return;
        };
        let mut sources: Vec<&str> = written.iter().map(|f| name(f.param)).collect();
        for &i in &used {
            if !sources.contains(&name(i)) {
                sources.push(name(i));
            }
        }
        let why = if written.is_empty() {
            "but a method's result borrows from `self` unless it says otherwise"
        } else {
            "but its `from` doesn't list it"
        };
        self.error(
            format!(
                "`{}` can {verb} a borrow from `{}`, {why}: write `{before} {ty} from {}`",
                self.fn_name,
                name(bad),
                sources.join(", ")
            ),
            span,
        );
    }

    fn is_var_live_after_current(&self, id: VarId) -> bool {
        if id == self.caller_var {
            return true;
        }
        let var = &self.vars[id];
        let name = var.name.as_str();
        let decl_depth = var.declared_depth;

        for scope in self.remaining_scopes.iter().rev() {
            if scope.block_depth < decl_depth {
                break;
            }
            if stmts_reference_name(scope.remaining, name) {
                return true;
            }
            if let Some(loop_d) = scope.loop_depth
                && decl_depth < loop_d
            {
                if let Some(cond) = scope.loop_cond
                    && expr_references_name(cond, name)
                {
                    return true;
                }
                if let Some(body) = scope.loop_stmts
                    && stmts_reference_name(body, name)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Checks whether `target` currently has any active borrow lock (immutable or mutable).
    /// Returns `(entry, is_call_arg_lock)`.
    fn find_active_lock(&self, target: VarId, need_mut: bool) -> Option<(BorrowEntry, bool)> {
        for lock in &self.scoped_locks {
            if lock.entry.target == target && (need_mut || lock.entry.mutable) {
                return Some((lock.entry, lock.in_call));
            }
        }
        for var in &self.vars {
            for entry in &var.holds_borrows {
                if entry.target == target && (need_mut || entry.mutable) {
                    return Some((*entry, false));
                }
            }
        }
        None
    }

    /// Verifies `target` can be read, mutated, or moved right now (after releasing dead NLL borrows).
    fn check_not_locked(&mut self, target: VarId, need_mut: bool, action: &str, span: Span) -> bool {
        self.release_dead_borrows();
        if let Some((lock, in_call)) = self.find_active_lock(target, need_mut) {
            let name = self.vars[target].name.clone();
            let msg = if in_call && (action == "borrow" || action == "mutably borrow") {
                format!(
                    "cannot borrow `{name}` multiple times in the same call when one borrow is `&mut`"
                )
            } else {
                let kind = if lock.mutable { "mutably " } else { "" };
                let why = if self.vars[self.caller_var]
                    .holds_borrows
                    .iter()
                    .any(|b| b.target == target && (need_mut || b.mutable))
                {
                    " (a pointer to it was stored through a `&mut` parameter, so the caller can still use it)"
                } else {
                    ""
                };
                format!("cannot {action} `{name}` while it is {kind}borrowed{why}")
            };
            let dup = self.diagnostics.last().is_some_and(|d| {
                (d.message.contains(&format!("`{name}` while it is"))
                    || d.message.contains(&format!("borrow `{name}` multiple times")))
                    && d.span.start >= span.start
                    && d.span.end <= span.end
            });
            if !dup {
                self.error(msg, span);
            }
            return false;
        }
        true
    }

    fn check_var_available(&mut self, id: VarId, span: Span) -> bool {
        match self.vars[id].move_state {
            MoveState::Available => true,
            MoveState::Moved(_) => {
                let name = self.vars[id].name.clone();
                self.error(format!("use of moved value `{name}`"), span);
                false
            }
            MoveState::ConditionallyMoved(_) => {
                let name = self.vars[id].name.clone();
                self.error(
                    format!("use of `{name}`, which may have been moved in an earlier branch"),
                    span,
                );
                false
            }
        }
    }

    /// Moves a value if its type is not auto-copy and it is a place expression.
    fn consume_value(&mut self, info: &ExprInfo, span: Span) {
        if info.ty.is_error() || self.registry.is_auto_copy(&info.ty) {
            return;
        }
        let Some(place) = &info.place else {
            return;
        };
        match place.kind {
            PlaceKind::DirectVar => {
                let Some(root) = place.root else {
                    return;
                };
                if !self.check_not_locked(root, true, "move", span) {
                    return;
                }
                self.vars[root].move_state = MoveState::Moved(span);
                self.vars[root].holds_borrows.clear();
            }
            PlaceKind::ThroughIndex | PlaceKind::ThroughArrayIndex => {
                self.error(
                    format!(
                        "cannot move non-copy value of type `{}` out of a container (borrow with `&`, copy with `.copy()`, or use `.pop()` / `.take()`)",
                        info.ty
                    ),
                    span,
                );
            }
            PlaceKind::ThroughDeref => {
                self.error(
                    format!(
                        "cannot move non-copy value of type `{}` through a pointer (borrow with `&` or copy with `.copy()`)",
                        info.ty
                    ),
                    span,
                );
            }
            PlaceKind::ThroughField => {
                self.error(
                    format!(
                        "cannot move non-copy field of type `{}` out of a struct (borrow with `&`, copy with `.copy()`, or use `.take()`)",
                        info.ty
                    ),
                    span,
                );
            }
        }
    }

    /// Collects all mutable target variables reachable through `place` (both direct and via `&mut` borrows).
    fn collect_write_targets(&self, place: &PlaceInfo) -> Vec<VarId> {
        let mut out = Vec::new();
        let mut stack = place.mut_targets.clone();
        if place.kind == PlaceKind::DirectVar
            && let Some(r) = place.root
        {
            stack.push(r);
        } else if matches!(
            place.kind,
            PlaceKind::ThroughField | PlaceKind::ThroughIndex | PlaceKind::ThroughArrayIndex
        )
            && let Some(r) = place.root
            && !self.vars[r].ty.is_ref_like()
        {
            stack.push(r);
        }
        while let Some(v) = stack.pop() {
            if out.contains(&v) {
                continue;
            }
            out.push(v);
            for b in &self.vars[v].holds_borrows {
                if b.mutable && !out.contains(&b.target) {
                    stack.push(b.target);
                }
            }
        }
        out
    }

    /// Enforces lifetime and borrow/depth propagation when storing `val` into `place`.
    fn record_place_write(
        &mut self,
        place: &PlaceInfo,
        val: &ExprInfo,
        span: Span,
        verb: &str,
    ) {
        let targets = self.collect_write_targets(place);
        let mut min_write_depth = place.write_depth;
        for &t in &targets {
            if matches!(self.vars[t].ty, Type::Ref { mutable: true, .. }) {
                min_write_depth = min_write_depth.min(self.vars[t].write_depth);
            } else {
                min_write_depth = min_write_depth.min(self.vars[t].declared_depth);
            }
        }

        if val.value_depth > min_write_depth {
            let target_name = targets
                .first()
                .or(place.root.as_ref())
                .map(|&id| self.vars[id].name.as_str())
                .unwrap_or("target");
            let msg = if verb == "push" {
                format!(
                    "cannot push value with shorter lifetime into `{target_name}` (use `.copy()` to store an owned copy)"
                )
            } else {
                format!(
                    "cannot {verb} value with shorter lifetime into outer variable `{target_name}` (use `.copy()` to store an owned copy)"
                )
            };
            self.error(msg, span);
        }

        // Propagate value_depth and borrows (preserving `mutable`!) to all targets.
        for &t in &targets {
            if let Some(param) = self.stand_in_param(t) {
                if self.registry.contains_borrow(&val.ty) {
                    self.check_store_in_param(param, &val.borrowed_vars, span);
                }
                continue;
            }
            self.vars[t].value_depth = self.vars[t].value_depth.max(val.value_depth);
            self.vars[t].holds_borrows.extend(val.borrowed_vars.iter().copied());
        }
        if let Some(r) = place.root
            && !targets.contains(&r)
        {
            self.vars[r].value_depth = self.vars[r].value_depth.max(val.value_depth);
            self.vars[r].holds_borrows.extend(val.borrowed_vars.iter().copied());
        }
        if min_write_depth == 0 && self.registry.contains_borrow(&val.ty) {
            self.keep_borrows_for_caller(&val.borrowed_vars);
        }
    }

    /// Checks the function body and verifies non-void functions return or fail along every path.
    fn check_body(&mut self, body: &'a Block) {
        let (_, diverges) = self.check_block(body, None, false);
        if self.return_type != Type::Void && !self.return_type.is_error() && !diverges {
            self.error(
                format!(
                    "function `{}` must return a value of type `{}` on all paths",
                    self.fn_name, self.return_type
                ),
                body.span,
            );
        }
    }

    fn check_block(
        &mut self,
        block: &'a Block,
        expected_tail: Option<&Type>,
        expect_value: bool,
    ) -> (ExprInfo, bool) {
        self.push_scope();
        let mut diverges = false;
        let mut tail_info = ExprInfo::void();

        let len = block.stmts.len();
        for (i, stmt) in block.stmts.iter().enumerate() {
            let is_last = i + 1 == len;
            self.remaining_scopes.push(RemainingScope {
                block_depth: self.block_depth,
                remaining: &block.stmts[i..],
                loop_depth: None,
                loop_stmts: None,
                loop_cond: None,
            });

            if expect_value
                && is_last
                && let StmtKind::Expr {
                    expr,
                    has_semi: false,
                } = &stmt.kind
            {
                let mut info = self.check_expr(expr, expected_tail);
                self.reject_unhandled_fallible(&info.ty, expr.span);
                self.consume_value(&info, expr.span);
                // Clear `place` before leaving this block so callers never touch inner block `VarId`s.
                info.place = None;
                if info.diverges {
                    diverges = true;
                }
                tail_info = info;
                self.remaining_scopes.pop();
                continue;
            }

            let stmt_div = self.check_stmt(stmt);
            if stmt_div {
                diverges = true;
            }
            self.remaining_scopes.pop();
        }

        // If the block produces a value, make sure no borrow/arena created inside THIS block escapes it.
        if expect_value && !diverges && tail_info.value_depth >= self.block_depth {
            self.error(
                "block value borrows or points into data freed at the end of this block",
                block.span,
            );
        }

        self.pop_scope();
        if diverges {
            (ExprInfo::never(), true)
        } else {
            (tail_info, false)
        }
    }

    /// Returns `true` if this statement always diverges.
    fn check_stmt(&mut self, stmt: &'a Stmt) -> bool {
        match &stmt.kind {
            StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            } => {
                let annotated = ty.as_ref().map(|t| self.resolve_value_type(t));
                let mut val_info = self.check_expr(value, annotated.as_ref());
                self.reject_unhandled_fallible(&val_info.ty, value.span);

                let final_ty = if let Some(exp) = &annotated {
                    self.check_assignable_type(exp, &mut val_info, value.span)
                } else {
                    self.finalize_inferred_type(&val_info.ty, value.span)
                };

                self.consume_value(&val_info, value.span);

                if val_info.value_depth > self.block_depth {
                    self.error(
                        "cannot store reference to temporary value; bind it to a variable with `let` first",
                        value.span,
                    );
                }

                let mut holds = val_info.borrowed_vars;
                holds.sort_by_key(|b| (b.target, b.mutable));
                holds.dedup_by_key(|b| (b.target, b.mutable));

                let var_write_depth = if !self.registry.mut_ref_inner_types(&final_ty).is_empty() {
                    val_info.write_depth.min(self.block_depth)
                } else {
                    self.block_depth
                };

                self.define_var(
                    name.name.clone(),
                    final_ty,
                    *mutable,
                    val_info.value_depth,
                    var_write_depth,
                    holds,
                );
                val_info.diverges
            }

            StmtKind::Assign { target, op, value } => self.check_assign_stmt(target, *op, value, stmt.span),

            StmtKind::Return(expr_opt) => {
                if let Some(expr) = expr_opt {
                    let expected = self.return_type.clone();
                    let mut info = self.check_expr(expr, Some(&expected));
                    self.reject_unhandled_fallible(&info.ty, expr.span);
                    if expected == Type::Void {
                        self.error(
                            format!("function `{}` returns `void`, not a value", self.fn_name),
                            expr.span,
                        );
                    } else {
                        self.check_assignable_type(&expected, &mut info, expr.span);
                        self.consume_value(&info, expr.span);
                        if info.value_depth > 0 {
                            self.error(
                                "cannot return a value that borrows a local variable (use `.copy()` to return an owned copy)",
                                expr.span,
                            );
                        }
                        self.check_result_sources(false, &info.borrowed_vars, expr.span);
                    }
                } else if self.return_type != Type::Void && !self.return_type.is_error() {
                    self.error(
                        format!("missing return value: expected `{}`", self.return_type),
                        stmt.span,
                    );
                }
                true
            }

            StmtKind::Fail(expr) => {
                let Some(err_ty) = self.error_type.clone() else {
                    self.error(
                        format!(
                            "`fail` used in function `{}` which does not declare `fails`",
                            self.fn_name
                        ),
                        stmt.span,
                    );
                    let _ = self.check_expr(expr, None);
                    return true;
                };
                let mut info = self.check_expr(expr, Some(&err_ty));
                self.reject_unhandled_fallible(&info.ty, expr.span);
                self.check_assignable_type(&err_ty, &mut info, expr.span);
                self.consume_value(&info, expr.span);
                if info.value_depth > 0 {
                    self.error(
                        "cannot `fail` with a value that borrows a local variable",
                        expr.span,
                    );
                }
                self.check_result_sources(true, &info.borrowed_vars, expr.span);
                true
            }

            StmtKind::Break => {
                if let Some(frame) = self.loop_frames.last_mut() {
                    frame.break_states.push(self.vars.clone());
                } else {
                    self.error("`break` can only be used inside a loop", stmt.span);
                }
                true
            }

            StmtKind::Continue => {
                if let Some(frame) = self.loop_frames.last_mut() {
                    frame.continue_states.push(self.vars.clone());
                } else {
                    self.error("`continue` can only be used inside a loop", stmt.span);
                }
                true
            }

            StmtKind::While { cond, body } => self.check_while_stmt(cond, body),

            StmtKind::For {
                binding,
                iter,
                body,
            } => self.check_for_stmt(binding, iter, body),

            StmtKind::Expr { expr, .. } => {
                let info = self.check_expr_with_mode(expr, None, false);
                self.reject_unhandled_fallible(&info.ty, expr.span);
                info.diverges
            }
        }
    }

    fn check_assign_stmt(
        &mut self,
        target: &'a Expr,
        op: AssignOp,
        value: &'a Expr,
        span: Span,
    ) -> bool {
        // Special handling for map index assignment `m[k] = v` so key move, depth, borrow, and alloc are checked!
        if op == AssignOp::Assign
            && let ExprKind::Index { object, index } = &target.kind
        {
            let obj = self.check_expr(object, None);
            self.reject_unhandled_fallible(&obj.ty, object.span);
            if obj.ty.is_error() {
                let _ = self.check_expr(index, None);
                let _ = self.check_expr(value, None);
                return false;
            }
            let (cur_ty, map_place) = self.auto_deref_place(&obj);
            if let Type::Map(k_ty, v_ty) = cur_ty {
                let Some(place) = map_place else {
                    self.error("cannot assign to a temporary map", target.span);
                    return false;
                };
                if !place.mutable {
                    let msg = if place.through_immutable_ref {
                        "cannot mutate map through an immutable pointer".to_string()
                    } else if let Some(r) = place.root {
                        format!(
                            "cannot mutate immutable variable `{}` (declare with `let mut`)",
                            self.vars[r].name
                        )
                    } else {
                        "cannot mutate immutable map".to_string()
                    };
                    self.error(msg, target.span);
                }
                if let Some(r) = place.root {
                    self.check_not_locked(r, true, "mutate", target.span);
                }
                let lock_count = self.push_two_phase_read_locks(&place, span);
                let mut k_info = self.check_expr(index, Some(&k_ty));
                self.reject_unhandled_fallible(&k_info.ty, index.span);
                self.check_assignable_type(&k_ty, &mut k_info, index.span);
                self.consume_value(&k_info, index.span);

                // Keep key borrows locked while evaluating value.
                let k_lock_start = self.scoped_locks.len();
                for b in &k_info.borrowed_vars {
                    self.scoped_locks.push(ScopedLock {
                        depth: self.block_depth + 1000,
                        entry: *b,
                        in_call: false,
                    });
                }

                let mut v_info = self.check_expr(value, Some(&v_ty));
                self.reject_unhandled_fallible(&v_info.ty, value.span);
                self.check_assignable_type(&v_ty, &mut v_info, value.span);
                // Consume value while target/key locks are still active so `m[k] = m` is rejected.
                self.consume_value(&v_info, value.span);
                self.scoped_locks.truncate(k_lock_start);
                self.pop_locks(lock_count);

                // Check self-borrows into map that could rehash on insert.
                let write_targets = self.collect_write_targets(&place);
                for b in k_info.borrowed_vars.iter().chain(v_info.borrowed_vars.iter()) {
                    if self.stand_in_param(b.target).is_some() {
                        continue;
                    }
                    if write_targets.contains(&b.target) || place.root == Some(b.target) {
                        let rname = self.vars[b.target].name.clone();
                        self.error(
                            format!("cannot store a borrow of `{rname}` into `{rname}` itself"),
                            span,
                        );
                    }
                }

                self.record_place_write(&place, &k_info, index.span, "assign");
                self.record_place_write(&place, &v_info, value.span, "assign");
                return v_info.diverges;
            }
            // Fall through for list/other index assignment — re-check via standard path below.
        }

        // Plain reassignment `x = expr` on a direct variable may re-initialize a moved `let mut`.
        let target_info = if op == AssignOp::Assign
            && let ExprKind::Ident(name) = &target.kind
        {
            if let Some(id) = self.lookup_var(name) {
                let var = self.vars[id].clone();
                ExprInfo {
                    ty: var.ty.clone(),
                    value_depth: var.value_depth,
                    write_depth: var.write_depth,
                    place: Some(PlaceInfo {
                        root: Some(id),
                        kind: PlaceKind::DirectVar,
                        mutable: var.is_mut,
                        through_immutable_ref: false,
                        place_depth: var.declared_depth,
                        write_depth: var.declared_depth,
                        mut_targets: vec![id],
                        key_borrows: Vec::new(),
                    }),
                    ..ExprInfo::error()
                }
            } else {
                self.error(format!("undefined variable `{name}`"), target.span);
                ExprInfo::error()
            }
        } else {
            self.check_expr(target, None)
        };

        if target_info.ty.is_error() {
            let _ = self.check_expr(value, None);
            return false;
        }

        let Some(place) = target_info.place.clone() else {
            self.error("cannot assign to a temporary value", target.span);
            let _ = self.check_expr(value, Some(&target_info.ty));
            return false;
        };

        // Check mutability of target.
        if !place.mutable {
            let msg = if place.through_immutable_ref {
                "cannot assign through an immutable pointer".to_string()
            } else if let Some(r) = place.root {
                let root_name = &self.vars[r].name;
                format!(
                    "cannot assign to immutable variable `{root_name}` (declare with `let mut`)"
                )
            } else {
                "cannot assign to a temporary value".to_string()
            };
            self.error(msg, target.span);
        }

        // Check target isn't currently borrowed.
        if op == AssignOp::Assign && place.kind == PlaceKind::DirectVar {
            if let Some(root) = place.root {
                self.release_dead_borrows();
                if let Some((lock, _)) = self.find_active_lock(root, true) {
                    let rname = self.vars[root].name.clone();
                    let kind = if lock.mutable { "mutably " } else { "" };
                    self.error(
                        format!("cannot reassign `{rname}` while it is {kind}borrowed"),
                        target.span,
                    );
                }
            }
        } else if let Some(r) = place.root {
            self.check_not_locked(r, true, "mutate", target.span);
        }

        // For indirect assignments (`xs[i] = rhs`, `u.f = rhs`, `*p = rhs`), lock target read-only during RHS
        // so `xs[0] = grow(&mut xs)` is rejected while `xs[0] = xs[1]` stays valid.
        let lock_count = if place.kind != PlaceKind::DirectVar {
            self.push_two_phase_read_locks(&place, span)
        } else {
            0
        };

        let mut val_info = if op == AssignOp::Assign {
            self.check_expr(value, Some(&target_info.ty))
        } else {
            self.check_compound_assign(op, &target_info.ty, value, span)
        };
        self.reject_unhandled_fallible(&val_info.ty, value.span);

        if op == AssignOp::Assign {
            self.check_assignable_type(&target_info.ty, &mut val_info, value.span);
            // Consume RHS while target locks are still active so `n.next = n` is rejected.
            self.consume_value(&val_info, value.span);
            self.pop_locks(lock_count);

            if place.kind == PlaceKind::DirectVar {
                if let Some(root) = place.root {
                    let target_max_depth = self.vars[root].declared_depth;
                    if val_info.value_depth > target_max_depth {
                        let rname = self.vars[root].name.clone();
                        self.error(
                            format!(
                                "cannot assign value with shorter lifetime into outer variable `{rname}` (use `.copy()` to store an owned copy)"
                            ),
                            value.span,
                        );
                    }
                    self.vars[root].move_state = MoveState::Available;
                    self.vars[root].value_depth = val_info.value_depth;
                    if !self.registry.mut_ref_inner_types(&target_info.ty).is_empty() {
                        self.vars[root].write_depth = val_info.write_depth.min(target_max_depth);
                    }
                    self.vars[root].holds_borrows = val_info.borrowed_vars;
                }
            } else {
                self.record_place_write(&place, &val_info, value.span, "assign");
            }
        } else {
            self.pop_locks(lock_count);
        }
        val_info.diverges
    }

    fn push_two_phase_read_locks(&mut self, place: &PlaceInfo, span: Span) -> usize {
        let mut count = 0;
        let targets = self.collect_write_targets(place);
        let mut seen = Vec::new();
        if let Some(r) = place.root {
            seen.push(r);
        }
        for t in targets {
            if !seen.contains(&t) {
                seen.push(t);
            }
        }
        for t in seen {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth + 1000,
                entry: BorrowEntry {
                    target: t,
                    mutable: false,
                    span,
                },
                in_call: false,
            });
            count += 1;
        }
        for b in &place.key_borrows {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth + 1000,
                entry: BorrowEntry { mutable: false, ..*b },
                in_call: false,
            });
            count += 1;
        }
        count
    }

    fn pop_locks(&mut self, count: usize) {
        let new_len = self.scoped_locks.len().saturating_sub(count);
        self.scoped_locks.truncate(new_len);
    }

    fn check_while_stmt(&mut self, cond: &'a Expr, body: &'a Block) -> bool {
        let loop_depth = self.block_depth + 1;
        let entry_len = self.vars.len();
        let entry_snap = self.snapshot_vars();
        let mut iter_entry = entry_snap.clone();
        let mut all_break_states: Vec<Vec<VarInfo>> = Vec::new();
        let prev_recheck_limit = self.recheck_outer_limit;

        self.remaining_scopes.push(RemainingScope {
            block_depth: loop_depth,
            remaining: &[],
            loop_depth: Some(loop_depth),
            loop_stmts: Some(&body.stmts),
            loop_cond: Some(cond),
        });

        let mut last_end_state = entry_snap.clone();
        let mut last_cond_state = entry_snap.clone();
        for pass in 0..4 {
            if pass > 0 {
                self.recheck_outer_limit = Some(
                    prev_recheck_limit.map_or(entry_len, |l| l.min(entry_len)),
                );
            }
            self.restore_vars(iter_entry.clone());
            self.loop_frames.push(LoopFrame::default());

            let cond_info = self.check_expr(cond, Some(&Type::Bool));
            self.reject_unhandled_fallible(&cond_info.ty, cond.span);
            if !cond_info.ty.is_error() && !cond_info.ty.is_never() && cond_info.ty != Type::Bool {
                self.error(
                    format!("`while` condition must be `bool`, found `{}`", cond_info.ty),
                    cond.span,
                );
            }
            // Capture state right after condition evaluates (the loop can exit here when `cond` is false).
            let mut cond_end = self.snapshot_vars();
            cond_end.truncate(entry_len);
            last_cond_state = cond_end;

            let (_, body_div) = self.check_block(body, None, false);
            let mut frame = self.loop_frames.pop().unwrap();
            let mut body_end = self.snapshot_vars();
            body_end.truncate(entry_len);
            for b in &mut frame.break_states {
                b.truncate(entry_len);
            }
            all_break_states.extend(frame.break_states);

            // Compute next back-edge state by merging `iter_entry`, normal body end (if not diverging), and `continue` states.
            let mut next_entry = iter_entry.clone();
            if !body_div {
                merge_into_var_state(&mut next_entry, &body_end);
                last_end_state = body_end;
            }
            for cont in &frame.continue_states {
                let n = cont.len().min(entry_len);
                merge_into_var_state(&mut next_entry, &cont[..n]);
            }

            if var_states_equiv(&iter_entry, &next_entry) {
                iter_entry = next_entry;
                break;
            }
            if let Some(limit) = prev_recheck_limit {
                let lim = entry_len.min(limit);
                if var_states_equiv(&iter_entry[..lim], &next_entry[..lim]) {
                    iter_entry = next_entry;
                    break;
                }
            }
            iter_entry = next_entry;
        }
        self.recheck_outer_limit = prev_recheck_limit;

        self.remaining_scopes.pop();

        // Post-loop state merges initial entry (0 iterations), loop back-edge, post-cond exit, and all `break` states.
        let mut post = entry_snap;
        merge_into_var_state(&mut post, &iter_entry);
        merge_into_var_state(&mut post, &last_cond_state);
        merge_into_var_state(&mut post, &last_end_state);
        for brk in &all_break_states {
            merge_into_var_state(&mut post, brk);
        }
        self.restore_vars(post);
        false
    }

    fn check_for_stmt(&mut self, binding: &Ident, iter: &'a Expr, body: &'a Block) -> bool {
        let iter_info = self.check_expr(iter, None);
        self.reject_unhandled_fallible(&iter_info.ty, iter.span);

        let loop_depth = self.block_depth + 1;
        let (elem_ty, elem_depth, elem_write_depth, loop_locks) =
            self.resolve_for_iter(&iter_info, loop_depth, iter.span);

        self.push_scope();
        for lock in &loop_locks {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth,
                entry: *lock,
                in_call: false,
            });
        }
        self.define_var(
            binding.name.clone(),
            elem_ty,
            false,
            elem_depth,
            elem_write_depth,
            loop_locks,
        );

        let entry_len = self.vars.len();
        let entry_snap = self.snapshot_vars();
        let scope_snap = self.scopes.last().unwrap().clone();
        let mut iter_entry = entry_snap.clone();
        let mut all_break_states: Vec<Vec<VarInfo>> = Vec::new();
        let prev_recheck_limit = self.recheck_outer_limit;

        self.remaining_scopes.push(RemainingScope {
            block_depth: loop_depth,
            remaining: &[],
            loop_depth: Some(loop_depth),
            loop_stmts: Some(&body.stmts),
            loop_cond: None,
        });

        let mut last_end_state = entry_snap.clone();
        for pass in 0..4 {
            if pass > 0 {
                self.recheck_outer_limit = Some(
                    prev_recheck_limit.map_or(entry_len, |l| l.min(entry_len)),
                );
            }
            self.restore_vars(iter_entry.clone());
            *self.scopes.last_mut().unwrap() = scope_snap.clone();
            self.loop_frames.push(LoopFrame::default());

            let mut body_div = false;
            for (i, s) in body.stmts.iter().enumerate() {
                self.remaining_scopes.push(RemainingScope {
                    block_depth: self.block_depth,
                    remaining: &body.stmts[i..],
                    loop_depth: None,
                    loop_stmts: None,
                    loop_cond: None,
                });
                if self.check_stmt(s) {
                    body_div = true;
                }
                self.remaining_scopes.pop();
            }

            let mut frame = self.loop_frames.pop().unwrap();
            let mut body_end = self.snapshot_vars();
            body_end.truncate(entry_len);
            for b in &mut frame.break_states {
                b.truncate(entry_len);
            }
            all_break_states.extend(frame.break_states);

            let mut next_entry = iter_entry.clone();
            if !body_div {
                merge_into_var_state(&mut next_entry, &body_end);
                last_end_state = body_end;
            }
            for cont in &frame.continue_states {
                let n = cont.len().min(entry_len);
                merge_into_var_state(&mut next_entry, &cont[..n]);
            }

            if var_states_equiv(&iter_entry, &next_entry) {
                iter_entry = next_entry;
                break;
            }
            if let Some(limit) = prev_recheck_limit {
                let lim = entry_len.min(limit);
                if var_states_equiv(&iter_entry[..lim], &next_entry[..lim]) {
                    iter_entry = next_entry;
                    break;
                }
            }
            iter_entry = next_entry;
        }
        self.recheck_outer_limit = prev_recheck_limit;

        self.remaining_scopes.pop();

        let mut post = entry_snap;
        merge_into_var_state(&mut post, &iter_entry);
        merge_into_var_state(&mut post, &last_end_state);
        for brk in &all_break_states {
            merge_into_var_state(&mut post, brk);
        }
        self.restore_vars(post);
        *self.scopes.last_mut().unwrap() = scope_snap;
        self.pop_scope();
        false
    }

    fn resolve_for_iter(
        &mut self,
        iter: &ExprInfo,
        loop_depth: usize,
        span: Span,
    ) -> (Type, usize, usize, Vec<BorrowEntry>) {
        match &iter.ty {
            Type::Error => (Type::Error, 0, usize::MAX, Vec::new()),
            Type::Range(inner) => ((**inner).clone(), 0, usize::MAX, Vec::new()),
            Type::Ref { mutable, inner } => match inner.as_ref() {
                Type::List(elem) | Type::Array(elem, _) => {
                    if *mutable
                        && iter
                            .place
                            .as_ref()
                            .is_some_and(|p| p.through_immutable_ref)
                    {
                        self.error(
                            "cannot mutably iterate through an immutable pointer",
                            span,
                        );
                    }
                    let mut locks = iter.borrowed_vars.clone();
                    if let Some(p) = &iter.place
                        && let Some(r) = p.root
                    {
                        self.check_not_locked(r, *mutable, "iterate over", span);
                        locks.push(BorrowEntry {
                            target: r,
                            mutable: *mutable,
                            span,
                        });
                    }
                    let item_ty = if self.registry.is_auto_copy(elem) && !*mutable {
                        (**elem).clone()
                    } else {
                        Type::make_ref(*mutable, (**elem).clone())
                    };
                    (item_ty, iter.value_depth, iter.write_depth, locks)
                }
                _ => {
                    self.error(format!("cannot iterate over `{}`", iter.ty), span);
                    (Type::Error, 0, usize::MAX, Vec::new())
                }
            },
            Type::List(elem) | Type::Array(elem, _) => {
                let mut locks = iter.borrowed_vars.clone();
                let item_is_copy = self.registry.is_auto_copy(elem);
                let depth = if let Some(p) = &iter.place {
                    if let Some(r) = p.root {
                        self.check_not_locked(r, false, "iterate over", span);
                        locks.push(BorrowEntry {
                            target: r,
                            mutable: false,
                            span,
                        });
                    }
                    if item_is_copy {
                        iter.value_depth
                    } else {
                        iter.value_depth.max(p.place_depth)
                    }
                } else if item_is_copy {
                    // Temporary list/array of copyable items (e.g. `text.lines()` -> `[&str]`):
                    // elements carry their own depth (`text`'s depth), not the temporary list's drop depth.
                    iter.value_depth
                } else {
                    // Temporary owned list/array of non-copy items (e.g. `make_users()`):
                    // dropped at the end of the `for` loop, so borrowed `&User` cannot escape the loop!
                    iter.value_depth.max(loop_depth)
                };
                let item_ty = if item_is_copy {
                    (**elem).clone()
                } else {
                    Type::make_ref(false, (**elem).clone())
                };
                (item_ty, depth, usize::MAX, locks)
            }
            other => {
                self.error(format!("cannot iterate over `{other}`"), span);
                (Type::Error, 0, usize::MAX, Vec::new())
            }
        }
    }

    fn check_compound_assign(
        &mut self,
        op: AssignOp,
        target_ty: &Type,
        value: &'a Expr,
        span: Span,
    ) -> ExprInfo {
        let val_info = self.check_expr(value, Some(target_ty));
        if target_ty.is_error() || val_info.ty.is_error() {
            return val_info;
        }
        let valid = match op {
            AssignOp::AddAssign | AssignOp::SubAssign | AssignOp::MulAssign | AssignOp::DivAssign => {
                target_ty.is_numeric() && *target_ty == val_info.ty
            }
            AssignOp::RemAssign
            | AssignOp::BitAndAssign
            | AssignOp::BitOrAssign
            | AssignOp::BitXorAssign
            | AssignOp::ShlAssign
            | AssignOp::ShrAssign => target_ty.is_int() && *target_ty == val_info.ty,
            AssignOp::Assign => true,
        };
        if !valid {
            self.error(
                format!(
                    "cannot apply `{}` to `{target_ty}` and `{}`",
                    op.as_str(),
                    val_info.ty
                ),
                span,
            );
        }
        val_info
    }

    // -------------------------------------------------------------------------
    // Expressions
    // -------------------------------------------------------------------------

    fn check_expr(&mut self, expr: &'a Expr, expected: Option<&Type>) -> ExprInfo {
        self.check_expr_with_mode(expr, expected, true)
    }

    fn check_expr_with_mode(
        &mut self,
        expr: &'a Expr,
        expected: Option<&Type>,
        in_value_pos: bool,
    ) -> ExprInfo {
        match &expr.kind {
            ExprKind::Literal(lit) => self.check_literal(lit, false, expected, expr.span),

            ExprKind::Ident(name) => {
                if let Some(id) = self.lookup_var(name) {
                    self.check_var_available(id, expr.span);
                    self.check_not_locked(id, false, "use", expr.span);
                    let var = self.vars[id].clone();
                    let place = PlaceInfo {
                        root: Some(id),
                        kind: PlaceKind::DirectVar,
                        mutable: var.is_mut,
                        through_immutable_ref: false,
                        place_depth: var.declared_depth,
                        write_depth: var.declared_depth,
                        mut_targets: vec![id],
                        key_borrows: Vec::new(),
                    };
                    return ExprInfo {
                        ty: var.ty,
                        value_depth: var.value_depth,
                        write_depth: var.write_depth,
                        borrowed_vars: var.holds_borrows,
                        place: Some(place),
                        ..ExprInfo::error()
                    };
                }
                self.error(format!("undefined variable `{name}`"), expr.span);
                ExprInfo::error()
            }

            ExprKind::List(elems) => self.check_list_literal(elems, expected, expr.span),
            ExprKind::ArrayRepeat { value, len } => {
                self.check_array_repeat(value, *len, expected, expr.span)
            }
            ExprKind::Map(entries) => self.check_map_literal(entries, expected, expr.span),

            ExprKind::Unary { op, expr: inner } => {
                self.check_unary(*op, inner, expected, expr.span)
            }

            ExprKind::Binary { left, op, right } => {
                self.check_binary(left, *op, right, expected, expr.span)
            }

            ExprKind::Cast { expr: inner, ty } => {
                let src = self.check_expr(inner, None);
                self.reject_unhandled_fallible(&src.ty, inner.span);
                let dst = self.resolve_value_type(ty);
                if !src.ty.is_error() && !dst.is_error() && !self.is_valid_cast(&src.ty, &dst) {
                    self.error(format!("cannot cast `{}` to `{dst}`", src.ty), expr.span);
                }
                ExprInfo::primitive(dst)
            }

            ExprKind::Range { start, end } => {
                let exp_elem = match expected {
                    Some(Type::Range(inner)) => Some(inner.as_ref()),
                    _ => None,
                };
                let (a, b) = if exp_elem.is_none() && is_untyped_numeric_literal(start) {
                    let b = self.check_expr(end, None);
                    let a_exp = if !b.ty.is_error() && b.ty.is_int() {
                        Some(&b.ty)
                    } else {
                        None
                    };
                    let a = self.check_expr(start, a_exp);
                    (a, b)
                } else {
                    let a = self.check_expr(start, exp_elem);
                    let b = if !a.ty.is_error() && a.ty.is_int() {
                        self.check_expr(end, Some(&a.ty))
                    } else {
                        self.check_expr(end, exp_elem)
                    };
                    (a, b)
                };
                self.reject_unhandled_fallible(&a.ty, start.span);
                self.reject_unhandled_fallible(&b.ty, end.span);

                if !a.ty.is_error() && !a.ty.is_int() {
                    self.error(
                        format!("range start must be an integer, found `{}`", a.ty),
                        start.span,
                    );
                    return ExprInfo::error();
                }
                if !b.ty.is_error() && !b.ty.is_int() {
                    self.error(
                        format!("range end must be an integer, found `{}`", b.ty),
                        end.span,
                    );
                    return ExprInfo::error();
                }
                if !a.ty.is_error() && !b.ty.is_error() && a.ty != b.ty {
                    self.error(
                        format!(
                            "range endpoints must have the same type, found `{}` and `{}`",
                            a.ty, b.ty
                        ),
                        expr.span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Range(Box::new(a.ty)))
            }

            ExprKind::Ternary {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.check_expr(cond, Some(&Type::Bool));
                self.reject_unhandled_fallible(&c.ty, cond.span);
                if !c.ty.is_error() && !c.ty.is_never() && c.ty != Type::Bool {
                    self.error(
                        format!("ternary condition must be `bool`, found `{}`", c.ty),
                        cond.span,
                    );
                }
                let snap = self.snapshot_vars();
                let mut t = self.check_expr(then_expr, expected);
                self.reject_unhandled_fallible(&t.ty, then_expr.span);
                self.consume_value(&t, then_expr.span);
                t.place = None;
                let after_then = self.snapshot_vars();

                self.restore_vars(snap);
                let e_expected = expected.or(if !t.ty.is_error() && !t.ty.is_never() {
                    Some(&t.ty)
                } else {
                    None
                });
                let mut e = self.check_expr(else_expr, e_expected);
                self.reject_unhandled_fallible(&e.ty, else_expr.span);
                self.consume_value(&e, else_expr.span);
                e.place = None;
                let after_else = self.snapshot_vars();

                self.merge_two_branches(after_then, t.diverges, after_else, e.diverges);
                self.merge_branch_expr_infos(t, e, expr.span)
            }

            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => self.check_if_expr(
                cond,
                then_branch,
                else_branch.as_deref(),
                expected,
                in_value_pos,
                expr.span,
            ),

            ExprKind::When { scrutinee, arms } => {
                self.check_when_expr(scrutinee, arms, expected, in_value_pos, expr.span)
            }

            ExprKind::Call { callee, args } => self.check_call(callee, args, expected, expr.span),

            ExprKind::Field { object, field } => self.check_field_access(object, field, expr.span),

            ExprKind::Index { object, index } => self.check_index(object, index, expr.span),

            ExprKind::Try(inner) => self.check_try_expr(inner, expr.span),

            ExprKind::ElseValue { expr: inner, fallback } => {
                self.check_else_value(inner, fallback, expected, expr.span)
            }

            ExprKind::ElseBlock {
                expr: inner,
                binding,
                block,
            } => self.check_else_block(inner, binding.as_ref(), block, expr.span),

            ExprKind::Block(block) => {
                let (info, _) = self.check_block(block, expected, in_value_pos);
                info
            }
        }
    }

    fn check_literal(
        &mut self,
        lit: &Literal,
        negated: bool,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let unwrapped_expected = match expected {
            Some(Type::Optional(inner)) => Some(inner.as_ref()),
            other => other,
        };

        match lit {
            Literal::Int { value, suffix } => {
                let target_int = if let Some(s) = suffix {
                    IntType::from_suffix(*s)
                } else if let Some(Type::Int(it)) = unwrapped_expected {
                    *it
                } else {
                    IntType::I64
                };

                let fits = if negated {
                    target_int.fits_negative(*value)
                } else {
                    target_int.fits_positive(*value)
                };

                if !fits {
                    if negated && !target_int.is_signed() {
                        self.error(
                            format!("cannot negate unsigned integer type `{}`", target_int.as_str()),
                            span,
                        );
                    } else {
                        let sign = if negated { "-" } else { "" };
                        self.error(
                            format!(
                                "integer literal `{sign}{value}` does not fit in `{}`",
                                target_int.as_str()
                            ),
                            span,
                        );
                    }
                    return ExprInfo::error();
                }

                ExprInfo::primitive(Type::Int(target_int))
            }
            Literal::Float { value, suffix } => {
                let target_float = if let Some(s) = suffix {
                    FloatType::from_suffix(*s)
                } else if let Some(Type::Float(ft)) = unwrapped_expected {
                    *ft
                } else {
                    FloatType::F64
                };
                if target_float == FloatType::F32 && !(*value as f32).is_finite() {
                    self.error("floating-point literal overflows `f32`", span);
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Float(target_float))
            }
            Literal::Char(_) => ExprInfo::primitive(Type::Char),
            Literal::Str(_) => ExprInfo::primitive(Type::StrView),
            Literal::Bool(_) => ExprInfo::primitive(Type::Bool),
            Literal::None => {
                if let Some(Type::Optional(_)) = expected {
                    ExprInfo::primitive(expected.unwrap().clone())
                } else {
                    ExprInfo::primitive(Type::Optional(Box::new(Type::Unknown)))
                }
            }
        }
    }

    fn check_list_literal(
        &mut self,
        elems: &'a [Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let exp_array = match expected {
            Some(Type::Array(inner, len)) => Some((inner.as_ref(), *len)),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::Array(inner, len) => Some((inner.as_ref(), *len)),
                _ => None,
            },
            _ => None,
        };
        if let Some((exp_elem, exp_len)) = exp_array {
            return self.check_array_literal(elems, exp_elem, exp_len, span);
        }

        let exp_elem = match expected {
            Some(Type::List(inner)) => Some(inner.as_ref()),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::List(inner) => Some(inner.as_ref()),
                _ => None,
            },
            _ => None,
        };

        if elems.is_empty() {
            let elem_ty = exp_elem.cloned().unwrap_or(Type::Unknown);
            return ExprInfo {
                ty: Type::List(Box::new(elem_ty)),
                ..ExprInfo::error()
            };
        }

        let mut inferred_elem: Option<Type> = exp_elem.cloned();
        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.scoped_locks.len();

        for el in elems {
            let mut info = self.check_expr(el, inferred_elem.as_ref());
            self.reject_unhandled_fallible(&info.ty, el.span);
            if let Some(et) = &inferred_elem {
                self.check_assignable_type(et, &mut info, el.span);
            } else if !info.ty.is_error() {
                inferred_elem = Some(self.finalize_inferred_type(&info.ty, el.span));
            }
            self.consume_value(&info, el.span);

            for b in &info.borrowed_vars {
                self.scoped_locks.push(ScopedLock {
                    depth: self.block_depth + 1000,
                    entry: *b,
                    in_call: true,
                });
            }

            max_depth = max_depth.max(info.value_depth);
            min_write_depth = min_write_depth.min(info.write_depth);
            borrows.extend(info.borrowed_vars);
        }

        self.scoped_locks.truncate(lock_start);
        let elem_ty = inferred_elem.unwrap_or(Type::Error);
        let _ = span;
        ExprInfo {
            ty: Type::List(Box::new(elem_ty)),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    fn check_array_literal(
        &mut self,
        elems: &'a [Expr],
        exp_elem: &Type,
        exp_len: usize,
        span: Span,
    ) -> ExprInfo {
        if elems.len() != exp_len {
            self.error(
                format!(
                    "expected fixed array of length {exp_len}, found {} element(s)",
                    elems.len()
                ),
                span,
            );
        }

        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.scoped_locks.len();

        for el in elems {
            let mut info = self.check_expr(el, Some(exp_elem));
            self.reject_unhandled_fallible(&info.ty, el.span);
            self.check_assignable_type(exp_elem, &mut info, el.span);
            self.consume_value(&info, el.span);

            for b in &info.borrowed_vars {
                self.scoped_locks.push(ScopedLock {
                    depth: self.block_depth + 1000,
                    entry: *b,
                    in_call: true,
                });
            }

            max_depth = max_depth.max(info.value_depth);
            min_write_depth = min_write_depth.min(info.write_depth);
            borrows.extend(info.borrowed_vars);
        }

        self.scoped_locks.truncate(lock_start);
        ExprInfo {
            ty: Type::Array(Box::new(exp_elem.clone()), exp_len),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    fn check_array_repeat(
        &mut self,
        value: &'a Expr,
        len: usize,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let exp_elem = match expected {
            Some(Type::Array(inner, _)) => Some(inner.as_ref()),
            Some(Type::Optional(opt)) => match opt.as_ref() {
                Type::Array(inner, _) => Some(inner.as_ref()),
                _ => None,
            },
            _ => None,
        };

        let mut info = self.check_expr(value, exp_elem);
        self.reject_unhandled_fallible(&info.ty, value.span);
        if let Some(et) = exp_elem {
            self.check_assignable_type(et, &mut info, value.span);
        }

        let elem_ty = if let Some(et) = exp_elem {
            et.clone()
        } else if info.ty.is_error() {
            Type::Error
        } else {
            self.finalize_inferred_type(&info.ty, value.span)
        };

        if !elem_ty.is_error() && !self.registry.is_auto_copy(&elem_ty) {
            self.error(
                format!(
                    "array repeat `[value; {len}]` requires a copyable element type, found `{elem_ty}`"
                ),
                span,
            );
        }

        let arr_ty = Type::Array(Box::new(elem_ty), len);
        check_array_size_limits(self.registry, &arr_ty, span, &mut self.diagnostics);

        ExprInfo {
            ty: arr_ty,
            value_depth: info.value_depth,
            write_depth: info.write_depth,
            borrowed_vars: info.borrowed_vars,
            ..ExprInfo::error()
        }
    }

    fn check_map_literal(
        &mut self,
        entries: &'a [(Expr, Expr)],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let (exp_k, exp_v) = match expected {
            Some(Type::Map(k, v)) => (Some(k.as_ref()), Some(v.as_ref())),
            _ => (None, None),
        };

        if entries.is_empty() {
            return ExprInfo {
                ty: Type::Map(
                    Box::new(exp_k.cloned().unwrap_or(Type::Unknown)),
                    Box::new(exp_v.cloned().unwrap_or(Type::Unknown)),
                ),
                ..ExprInfo::error()
            };
        }

        let mut k_ty = exp_k.cloned();
        let mut v_ty = exp_v.cloned();
        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.scoped_locks.len();

        for (k, v) in entries {
            let mut ki = self.check_expr(k, k_ty.as_ref());
            self.reject_unhandled_fallible(&ki.ty, k.span);
            if let Some(kt) = &k_ty {
                self.check_assignable_type(kt, &mut ki, k.span);
            } else if !ki.ty.is_error() {
                let inf = self.finalize_inferred_type(&ki.ty, k.span);
                if !inf.is_valid_map_key() {
                    self.error(
                        format!(
                            "type `{inf}` cannot be used as a map key (use an integer, `bool`, `char`, `str`, or `&str`)"
                        ),
                        k.span,
                    );
                }
                k_ty = Some(inf);
            }
            self.consume_value(&ki, k.span);
            for b in &ki.borrowed_vars {
                self.scoped_locks.push(ScopedLock {
                    depth: self.block_depth + 1000,
                    entry: *b,
                    in_call: true,
                });
            }

            let mut vi = self.check_expr(v, v_ty.as_ref());
            self.reject_unhandled_fallible(&vi.ty, v.span);
            if let Some(vt) = &v_ty {
                self.check_assignable_type(vt, &mut vi, v.span);
            } else if !vi.ty.is_error() {
                v_ty = Some(self.finalize_inferred_type(&vi.ty, v.span));
            }
            self.consume_value(&vi, v.span);
            for b in &vi.borrowed_vars {
                self.scoped_locks.push(ScopedLock {
                    depth: self.block_depth + 1000,
                    entry: *b,
                    in_call: true,
                });
            }

            max_depth = max_depth.max(ki.value_depth).max(vi.value_depth);
            min_write_depth = min_write_depth.min(ki.write_depth).min(vi.write_depth);
            borrows.extend(ki.borrowed_vars);
            borrows.extend(vi.borrowed_vars);
        }

        self.scoped_locks.truncate(lock_start);
        let _ = span;
        ExprInfo {
            ty: Type::Map(
                Box::new(k_ty.unwrap_or(Type::Error)),
                Box::new(v_ty.unwrap_or(Type::Error)),
            ),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    fn check_unary(
        &mut self,
        op: UnaryOp,
        inner: &'a Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        match op {
            UnaryOp::Neg => {
                if let ExprKind::Literal(lit @ (Literal::Int { .. } | Literal::Float { .. })) =
                    &inner.kind
                {
                    return self.check_literal(lit, true, expected, span);
                }
                let info = self.check_expr(inner, expected);
                self.reject_unhandled_fallible(&info.ty, inner.span);
                match info.ty {
                    Type::Int(it) if it.is_signed() => ExprInfo::primitive(Type::Int(it)),
                    Type::Int(it) => {
                        self.error(
                            format!("cannot apply unary `-` to unsigned type `{}`", it.as_str()),
                            span,
                        );
                        ExprInfo::error()
                    }
                    Type::Float(ft) => ExprInfo::primitive(Type::Float(ft)),
                    Type::Error => ExprInfo::error(),
                    other => {
                        self.error(format!("cannot apply unary `-` to `{other}`"), span);
                        ExprInfo::error()
                    }
                }
            }
            UnaryOp::Not => {
                let info = self.check_expr(inner, Some(&Type::Bool));
                self.reject_unhandled_fallible(&info.ty, inner.span);
                if !info.ty.is_error() && info.ty != Type::Bool {
                    self.error(
                        format!("cannot apply `!` to `{}` (expected `bool`)", info.ty),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
            UnaryOp::BitNot => {
                let info = self.check_expr(inner, expected);
                self.reject_unhandled_fallible(&info.ty, inner.span);
                if !info.ty.is_error() && !info.ty.is_int() {
                    self.error(
                        format!(
                            "cannot apply bitwise `~` to `{}` (expected an integer)",
                            info.ty
                        ),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(info.ty)
            }
            UnaryOp::Deref => {
                let info = self.check_expr(inner, None);
                self.reject_unhandled_fallible(&info.ty, inner.span);
                match info.ty.clone() {
                    Type::Ref {
                        mutable,
                        inner: pointee,
                    } => {
                        let through_imm = info
                            .place
                            .as_ref()
                            .is_some_and(|p| p.through_immutable_ref)
                            || !mutable;
                        let mut_targets: Vec<VarId> = info
                            .borrowed_vars
                            .iter()
                            .filter(|b| b.mutable)
                            .map(|b| b.target)
                            .collect();
                        let place = PlaceInfo {
                            root: info.place.as_ref().and_then(|p| p.root),
                            kind: PlaceKind::ThroughDeref,
                            mutable: mutable && !through_imm,
                            through_immutable_ref: through_imm,
                            place_depth: info.value_depth,
                            write_depth: info.write_depth,
                            mut_targets,
                            key_borrows: Vec::new(),
                        };
                        ExprInfo {
                            ty: *pointee,
                            value_depth: info.value_depth,
                            write_depth: info.write_depth,
                            borrowed_vars: info.borrowed_vars,
                            place: Some(place),
                            ..ExprInfo::error()
                        }
                    }
                    Type::Optional(_) => {
                        self.error(
                            format!(
                                "cannot dereference optional pointer `{}` directly; handle `none` with `else` first",
                                info.ty
                            ),
                            span,
                        );
                        ExprInfo::error()
                    }
                    Type::Error => ExprInfo::error(),
                    other => {
                        self.error(
                            format!("cannot dereference non-pointer type `{other}`"),
                            span,
                        );
                        ExprInfo::error()
                    }
                }
            }
            UnaryOp::Ref | UnaryOp::RefMut => {
                let mutable = op == UnaryOp::RefMut;
                // When taking `&x` or `&mut x` directly on an identifier, defer the lock check to
                // `Ref`/`RefMut` below so the diagnostic points to the full `&x`/`&mut x` span
                // and reports call-site aliasing clearly (`borrowed-twice`).
                let info = if let ExprKind::Ident(name) = &inner.kind {
                    if let Some(id) = self.lookup_var(name) {
                        self.check_var_available(id, inner.span);
                        let var = self.vars[id].clone();
                        ExprInfo {
                            ty: var.ty,
                            value_depth: var.value_depth,
                            write_depth: var.write_depth,
                            borrowed_vars: var.holds_borrows,
                            place: Some(PlaceInfo {
                                root: Some(id),
                                kind: PlaceKind::DirectVar,
                                mutable: var.is_mut,
                                through_immutable_ref: false,
                                place_depth: var.declared_depth,
                                write_depth: var.declared_depth,
                                mut_targets: vec![id],
                                key_borrows: Vec::new(),
                            }),
                            ..ExprInfo::error()
                        }
                    } else {
                        self.error(format!("undefined variable `{name}`"), inner.span);
                        ExprInfo::error()
                    }
                } else {
                    self.check_expr(inner, None)
                };
                self.reject_unhandled_fallible(&info.ty, inner.span);
                if info.ty.is_error() {
                    return ExprInfo::error();
                }

                let mut borrows: Vec<BorrowEntry> = info
                    .borrowed_vars
                    .iter()
                    .map(|b| BorrowEntry {
                        target: b.target,
                        mutable: b.mutable && mutable,
                        span,
                    })
                    .collect();

                let (depth, write_depth) = if let Some(place) = &info.place {
                    if mutable && !place.mutable {
                        if place.through_immutable_ref {
                            self.error(
                                "cannot borrow as `&mut` through an immutable `&` pointer",
                                span,
                            );
                        } else if let Some(r) = place.root {
                            let rname = &self.vars[r].name;
                            self.error(
                                format!(
                                    "cannot borrow `{rname}` as `&mut` because it is not declared `let mut`"
                                ),
                                span,
                            );
                        } else {
                            self.error("cannot borrow immutable place as `&mut`", span);
                        }
                    }

                    if let Some(r) = place.root {
                        self.check_not_locked(
                            r,
                            mutable,
                            if mutable { "mutably borrow" } else { "borrow" },
                            span,
                        );
                        borrows.push(BorrowEntry {
                            target: r,
                            mutable,
                            span,
                        });
                    }

                    (place.place_depth.max(info.value_depth), place.write_depth)
                } else if mutable {
                    self.error("cannot take `&mut` of a temporary value", span);
                    (self.block_depth + 1, usize::MAX)
                } else {
                    (self.block_depth + 1, usize::MAX)
                };

                let out_ty = Type::make_ref(mutable, info.ty);

                ExprInfo {
                    ty: out_ty,
                    beyond_depth: Some(info.value_depth),
                    value_depth: depth,
                    write_depth,
                    borrowed_vars: borrows,
                    place: None,
                    ..ExprInfo::error()
                }
            }
        }
    }

    /// A comparison reads its left side in place after the right side has run (`j == eat(j)`),
    /// so whatever the left side owns or borrows must stay alive until then.
    fn lock_compared_operand(&mut self, l: &ExprInfo, span: Span) {
        if l.ty.is_error() || l.ty.is_numeric() || matches!(l.ty, Type::Bool | Type::Char) {
            return;
        }
        let mut entries = l.borrowed_vars.clone();
        if !self.registry.is_auto_copy(&l.ty)
            && let Some(r) = l.place.as_ref().and_then(|p| p.root)
        {
            entries.push(BorrowEntry { target: r, mutable: false, span });
        }
        for entry in entries {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth + 1000,
                entry: BorrowEntry { mutable: false, ..entry },
                in_call: false,
            });
        }
    }

    fn check_binary(
        &mut self,
        left: &'a Expr,
        op: BinaryOp,
        right: &'a Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let is_arith_or_bit = matches!(
            op,
            BinaryOp::Add
                | BinaryOp::Sub
                | BinaryOp::Mul
                | BinaryOp::Div
                | BinaryOp::Rem
                | BinaryOp::BitAnd
                | BinaryOp::BitOr
                | BinaryOp::BitXor
                | BinaryOp::Shl
                | BinaryOp::Shr
        );
        let left_expected = if is_arith_or_bit {
            expected
        } else if matches!(op, BinaryOp::And | BinaryOp::Or) {
            Some(&Type::Bool)
        } else {
            None
        };

        let (l, r) = if left_expected.is_none()
            && is_untyped_numeric_literal(left)
            && !is_untyped_numeric_literal(right)
        {
            let r = self.check_expr(right, None);
            let l_exp = if !r.ty.is_error() && r.ty.is_numeric() {
                Some(&r.ty)
            } else {
                None
            };
            let l = self.check_expr(left, l_exp);
            (l, r)
        } else {
            let l = self.check_expr(left, left_expected);
            let right_expected = match op {
                BinaryOp::And | BinaryOp::Or => Some(&Type::Bool),
                _ if !l.ty.is_error() && l.ty != Type::Unknown => Some(&l.ty),
                _ => left_expected,
            };
            let lock_start = self.scoped_locks.len();
            if matches!(
                op,
                BinaryOp::Eq
                    | BinaryOp::NotEq
                    | BinaryOp::Lt
                    | BinaryOp::LtEq
                    | BinaryOp::Gt
                    | BinaryOp::GtEq
            ) {
                self.lock_compared_operand(&l, left.span);
            }
            let r = self.check_expr(right, right_expected);
            self.scoped_locks.truncate(lock_start);
            (l, r)
        };
        self.reject_unhandled_fallible(&l.ty, left.span);
        self.reject_unhandled_fallible(&r.ty, right.span);

        if l.ty.is_error() || r.ty.is_error() {
            return ExprInfo::error();
        }

        match op {
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div => {
                if !l.ty.is_numeric() || l.ty != r.ty {
                    self.error(
                        format!(
                            "cannot apply `{}` to `{}` and `{}` (use an explicit `as` cast if types differ)",
                            op.as_str(),
                            l.ty,
                            r.ty
                        ),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(l.ty)
            }
            BinaryOp::Rem
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::Shl
            | BinaryOp::Shr => {
                if !l.ty.is_int() || l.ty != r.ty {
                    self.error(
                        format!(
                            "cannot apply `{}` to `{}` and `{}` (expected matching integer types)",
                            op.as_str(),
                            l.ty,
                            r.ty
                        ),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(l.ty)
            }
            BinaryOp::Eq | BinaryOp::NotEq => {
                if matches!(
                    (&l.ty, &r.ty),
                    (Type::Optional(a), Type::Optional(b)) if **a == Type::Unknown && **b == Type::Unknown
                ) {
                    self.error("cannot infer type of `none` in comparison", span);
                    return ExprInfo::error();
                }
                let compat = l.ty == r.ty
                    || matches!((&l.ty, &r.ty), (Type::Optional(_), Type::Optional(inner)) if **inner == Type::Unknown)
                    || matches!((&l.ty, &r.ty), (Type::Optional(inner), Type::Optional(_)) if **inner == Type::Unknown);
                if !compat {
                    self.error(
                        format!(
                            "cannot compare `{}` and `{}` with `{}`",
                            l.ty,
                            r.ty,
                            op.as_str()
                        ),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
            BinaryOp::Lt | BinaryOp::LtEq | BinaryOp::Gt | BinaryOp::GtEq => {
                let orderable = l.ty.is_numeric()
                    || l.ty == Type::Char
                    || l.ty == Type::Str
                    || l.ty == Type::StrView;
                if !orderable || l.ty != r.ty {
                    self.error(
                        format!(
                            "cannot compare `{}` and `{}` with `{}`",
                            l.ty,
                            r.ty,
                            op.as_str()
                        ),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
            BinaryOp::And | BinaryOp::Or => {
                if l.ty != Type::Bool || r.ty != Type::Bool {
                    self.error(
                        format!(
                            "logical `{}` requires `bool` operands, found `{}` and `{}`",
                            op.as_str(),
                            l.ty,
                            r.ty
                        ),
                        span,
                    );
                    return ExprInfo::error();
                }
                ExprInfo::primitive(Type::Bool)
            }
        }
    }

    /// Only primitive scalar casts are permitted (`as` can never duplicate non-copy values or forge references/chars).
    fn is_valid_cast(&self, src: &Type, dst: &Type) -> bool {
        matches!(
            (src, dst),
            (Type::Int(_) | Type::Float(_), Type::Int(_) | Type::Float(_))
                | (Type::Char, Type::Int(_) | Type::Char)
                | (Type::Int(IntType::U8), Type::Char)
                | (Type::Bool, Type::Int(_) | Type::Bool)
        )
    }

    fn check_if_expr(
        &mut self,
        cond: &'a Expr,
        then_branch: &'a Block,
        else_branch: Option<&'a ElseBranch>,
        expected: Option<&Type>,
        expect_value: bool,
        span: Span,
    ) -> ExprInfo {
        let c = self.check_expr(cond, Some(&Type::Bool));
        self.reject_unhandled_fallible(&c.ty, cond.span);
        if !c.ty.is_error() && !c.ty.is_never() && c.ty != Type::Bool {
            self.error(
                format!("`if` condition must be `bool`, found `{}`", c.ty),
                cond.span,
            );
        }

        let snap = self.snapshot_vars();
        let (then_info, then_div) = self.check_block(then_branch, expected, expect_value);
        let after_then = self.snapshot_vars();

        self.restore_vars(snap);
        let (else_info, else_div) = match else_branch {
            Some(ElseBranch::Block(b)) => {
                let branch_exp =
                    expected.or(if expect_value && !then_div && !then_info.ty.is_error() {
                        Some(&then_info.ty)
                    } else {
                        None
                    });
                self.check_block(b, branch_exp, expect_value)
            }
            Some(ElseBranch::If(nested)) => {
                let info = self.check_expr_with_mode(nested, expected, expect_value);
                let div = info.diverges;
                (info, div)
            }
            None => {
                if expect_value {
                    self.error(
                        "`if` expression used as a value must have an `else` branch",
                        span,
                    );
                }
                (ExprInfo::void(), false)
            }
        };
        let after_else = self.snapshot_vars();

        self.merge_two_branches(after_then, then_div, after_else, else_div);

        if then_div && else_div {
            return ExprInfo::never();
        }
        if !expect_value {
            return ExprInfo::void();
        }
        self.merge_branch_expr_infos(then_info, else_info, span)
    }

    fn check_when_expr(
        &mut self,
        scrutinee: &'a Expr,
        arms: &'a [WhenArm],
        expected: Option<&Type>,
        expect_value: bool,
        span: Span,
    ) -> ExprInfo {
        let scr_info = self.check_expr(scrutinee, None);
        self.reject_unhandled_fallible(&scr_info.ty, scrutinee.span);
        if scr_info.ty.is_error() {
            return ExprInfo::error();
        }
        if arms.is_empty() {
            self.error("`when` expression must have at least one arm", span);
            return ExprInfo::error();
        }

        let (enum_name, borrowed_mut) = match &scr_info.ty {
            Type::Enum(name) => (Some(name.clone()), None),
            Type::Ref { mutable, inner } => match inner.as_ref() {
                Type::Enum(name) => (Some(name.clone()), Some(*mutable)),
                _ => (None, Some(*mutable)),
            },
            _ => (None, None),
        };

        let mut covered_variants: HashSet<String> = HashSet::new();
        let mut covered_bools = (false, false);
        let mut has_wildcard = false;

        // Matching an owned enum by value that binds any non-copy payload field moves the enum.
        if let Some(ename) = &enum_name
            && borrowed_mut.is_none()
            && let Some(edef) = self.registry.enums.get(ename)
        {
            let moves_non_copy = arms.iter().any(|a| match &a.pattern {
                Pattern::Variant { name, bindings, .. } if !bindings.is_empty() => edef
                    .variants
                    .iter()
                    .find(|v| v.name == name.name)
                    .is_some_and(|v| {
                        v.fields
                            .iter()
                            .any(|(_, fty, _)| !self.registry.is_auto_copy(fty))
                    }),
                _ => false,
            });
            if moves_non_copy {
                self.consume_value(&scr_info, scrutinee.span);
            }
        }

        let snap = self.snapshot_vars();
        let mut arm_states: Vec<(Vec<VarInfo>, bool)> = Vec::new();
        let mut merged_info: Option<ExprInfo> = None;

        for arm in arms {
            self.restore_vars(snap.clone());
            self.push_scope();

            match &arm.pattern {
                Pattern::Wildcard(_) => {
                    has_wildcard = true;
                }
                Pattern::Literal {
                    neg,
                    lit,
                    span: pspan,
                } => {
                    let pat_target = match &scr_info.ty {
                        Type::Optional(inner) => inner.as_ref(),
                        Type::Ref { inner, .. } => inner.as_ref(),
                        other => other,
                    };
                    if matches!(lit, Literal::None) {
                        if !matches!(scr_info.ty, Type::Optional(_)) {
                            self.error(
                                format!(
                                    "`none` pattern cannot match non-optional type `{}`",
                                    scr_info.ty
                                ),
                                *pspan,
                            );
                        }
                    } else {
                        let lit_info = self.check_literal(lit, *neg, Some(pat_target), *pspan);
                        if !lit_info.ty.is_error() && lit_info.ty != *pat_target {
                            self.error(
                                format!(
                                    "pattern type `{}` does not match `when` scrutinee `{}`",
                                    lit_info.ty, scr_info.ty
                                ),
                                *pspan,
                            );
                        }
                        if let Literal::Bool(b) = lit {
                            if *b {
                                covered_bools.0 = true;
                            } else {
                                covered_bools.1 = true;
                            }
                        }
                    }
                }
                Pattern::Variant {
                    qualifier,
                    name,
                    bindings,
                    span: pspan,
                } => {
                    if let Some(ename) = &enum_name {
                        if let Some(q) = qualifier
                            && q.name != *ename
                        {
                            self.error(
                                format!(
                                    "pattern qualifier `{}` does not match enum `{ename}`",
                                    q.name
                                ),
                                q.span,
                            );
                        }
                        let def = self.registry.enums.get(ename).cloned();
                        if let Some(edef) = def {
                            if let Some(vdef) = edef.variants.iter().find(|v| v.name == name.name) {
                                if !covered_variants.insert(name.name.clone()) {
                                    self.error(
                                        format!("duplicate `when` arm for variant `{}`", name.name),
                                        *pspan,
                                    );
                                }
                                if bindings.len() != vdef.fields.len() {
                                    self.error(
                                        format!(
                                            "variant `{ename}.{}` has {} field(s), found {} binding(s)",
                                            name.name,
                                            vdef.fields.len(),
                                            bindings.len()
                                        ),
                                        *pspan,
                                    );
                                } else {
                                    for (b, (_, fty, _)) in bindings.iter().zip(&vdef.fields) {
                                        let is_copy = self.registry.is_auto_copy(fty);
                                        let (bind_ty, bind_write_depth, mut bind_borrows) =
                                            if is_copy {
                                                (
                                                    fty.clone(),
                                                    usize::MAX,
                                                    scr_info.borrowed_vars.clone(),
                                                )
                                            } else if let Some(is_mut) = borrowed_mut {
                                                let mut bs = scr_info.borrowed_vars.clone();
                                                if let Some(p) = &scr_info.place
                                                    && let Some(r) = p.root
                                                {
                                                    bs.push(BorrowEntry {
                                                        target: r,
                                                        mutable: is_mut,
                                                        span: b.span,
                                                    });
                                                }
                                                let bt = Type::make_ref(is_mut, fty.clone());
                                                (bt, scr_info.write_depth, bs)
                                            } else {
                                                (
                                                    fty.clone(),
                                                    scr_info.write_depth.min(self.block_depth),
                                                    scr_info.borrowed_vars.clone(),
                                                )
                                            };
                                        bind_borrows.sort_by_key(|x| (x.target, x.mutable));
                                        bind_borrows.dedup_by_key(|x| (x.target, x.mutable));
                                        self.define_var(
                                            b.name.clone(),
                                            bind_ty,
                                            false,
                                            scr_info.value_depth,
                                            bind_write_depth,
                                            bind_borrows,
                                        );
                                    }
                                }
                            } else {
                                self.error(
                                    format!("enum `{ename}` has no variant `{}`", name.name),
                                    *pspan,
                                );
                            }
                        }
                    } else {
                        self.error(
                            format!(
                                "variant pattern `{}` cannot match non-enum type `{}`",
                                name.name, scr_info.ty
                            ),
                            *pspan,
                        );
                    }
                }
            }

            let arm_exp = expected.or(merged_info.as_ref().map(|m| &m.ty));
            let (arm_info, arm_div) = self.check_block(&arm.body, arm_exp, expect_value);
            self.pop_scope();
            arm_states.push((self.snapshot_vars(), arm_div));

            if expect_value && !arm_div {
                merged_info = Some(match merged_info {
                    None => arm_info,
                    Some(prev) => self.merge_branch_expr_infos(prev, arm_info, arm.span),
                });
            }
        }

        // Exhaustiveness check.
        if let Some(ename) = &enum_name
            && !has_wildcard
            && let Some(edef) = self.registry.enums.get(ename)
        {
            let missing: Vec<&str> = edef
                .variants
                .iter()
                .filter(|v| !covered_variants.contains(&v.name))
                .map(|v| v.name.as_str())
                .collect();
            if !missing.is_empty() {
                self.error(
                    format!(
                        "non-exhaustive `when` on enum `{ename}`: missing variant(s): {}",
                        missing.join(", ")
                    ),
                    span,
                );
            }
        } else if scr_info.ty == Type::Bool && !has_wildcard && !(covered_bools.0 && covered_bools.1)
        {
            self.error(
                "non-exhaustive `when` on `bool`: handle both `true` and `false` or add `_`",
                span,
            );
        } else if enum_name.is_none() && scr_info.ty != Type::Bool && !has_wildcard {
            self.error(
                format!(
                    "non-exhaustive `when` on `{}`: add a `_` wildcard arm",
                    scr_info.ty
                ),
                span,
            );
        }

        let all_diverge = arm_states.iter().all(|(_, d)| *d);
        self.merge_many_branches(snap, arm_states);

        if all_diverge {
            ExprInfo::never()
        } else if expect_value {
            merged_info.unwrap_or_else(ExprInfo::void)
        } else {
            ExprInfo::void()
        }
    }

    // -------------------------------------------------------------------------
    // Calls, constructors, built-ins, and methods
    // -------------------------------------------------------------------------

    fn check_call(
        &mut self,
        callee: &'a Expr,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        // 1. A function on a type, `User.create("Ada")`, or an enum variant, `Shape.Circle(3.0)`
        if let ExprKind::Field { object, field } = &callee.kind
            && let ExprKind::Ident(tname) = &object.kind
            && self.lookup_var(tname).is_none()
        {
            let is_enum = self.registry.enums.contains_key(tname);
            if is_enum || self.registry.structs.contains_key(tname) {
                let sig = self
                    .registry
                    .functions
                    .get(&format!("{tname}.{}", field.name))
                    .cloned();
                let problem = match sig {
                    Some(sig) if !sig.has_self => {
                        return self.check_user_fn_call(&sig, None, args, span);
                    }
                    Some(_) => format!(
                        "`{}` takes `self`, so call it on a value: `value.{}(...)`",
                        field.name, field.name
                    ),
                    None if is_enum => return self.check_enum_ctor(tname, field, args, span),
                    None => format!("struct `{tname}` has no function `{}`", field.name),
                };
                self.error(problem, field.span);
                for arg in args {
                    let _ = self.check_expr(&arg.value, None);
                }
                return ExprInfo::error();
            }
        }

        // 2. Method call: `receiver.method(args...)`
        if let ExprKind::Field { object, field } = &callee.kind {
            return self.check_method_call(object, field, args, expected, span);
        }

        // 3. Direct identifier call: built-in, struct constructor, or user function
        let ExprKind::Ident(fname) = &callee.kind else {
            self.error("expression is not callable", callee.span);
            return ExprInfo::error();
        };

        // Built-in `print(...)` (locks earlier args' borrows across later args)
        if fname == "print" {
            let lock_start = self.scoped_locks.len();
            for arg in args {
                if arg.name.is_some() {
                    self.error("`print` does not take named arguments", arg.span);
                }
                let info = self.check_expr(&arg.value, None);
                self.reject_unhandled_fallible(&info.ty, arg.value.span);
                for b in &info.borrowed_vars {
                    self.scoped_locks.push(ScopedLock {
                        depth: self.block_depth + 1000,
                        entry: *b,
                        in_call: true,
                    });
                }
                // `print(j, eat(j))`: `j` is read in place, so it must stay alive until every arg is ready.
                if let Some(p) = &info.place
                    && let Some(r) = p.root
                    && (matches!(info.ty, Type::Ref { .. }) || !self.registry.is_auto_copy(&info.ty))
                {
                    self.scoped_locks.push(ScopedLock {
                        depth: self.block_depth + 1000,
                        entry: BorrowEntry {
                            target: r,
                            mutable: false,
                            span: arg.span,
                        },
                        in_call: true,
                    });
                }
            }
            self.scoped_locks.truncate(lock_start);
            return ExprInfo::void();
        }

        // Built-in `str(view)` -> owned `str`
        if fname == "str" {
            if args.len() != 1 || args[0].name.is_some() {
                self.error("`str(...)` expects 1 positional `&str` argument", span);
                return ExprInfo::error();
            }
            let arg_info = self.check_expr(&args[0].value, Some(&Type::StrView));
            self.reject_unhandled_fallible(&arg_info.ty, args[0].value.span);
            if !arg_info.ty.is_error() && arg_info.ty != Type::StrView && arg_info.ty != Type::Str {
                self.error(
                    format!("`str(...)` expects `&str`, found `{}`", arg_info.ty),
                    args[0].span,
                );
            }
            return ExprInfo {
                ty: Type::Str,
                ..ExprInfo::error()
            };
        }

        // Built-in `read_file(path: &str) -> str fails &str` (static error message, `err_depth = 0`)
        if fname == "read_file" {
            if args.len() != 1 || args[0].name.is_some() {
                self.error("`read_file(...)` expects 1 positional `&str` argument", span);
                return ExprInfo::error();
            }
            let arg_info = self.check_expr(&args[0].value, Some(&Type::StrView));
            self.reject_unhandled_fallible(&arg_info.ty, args[0].value.span);
            if !arg_info.ty.is_error() && arg_info.ty != Type::StrView {
                self.error(
                    format!("`read_file` expects `&str`, found `{}`", arg_info.ty),
                    args[0].span,
                );
            }
            return ExprInfo {
                ty: Type::Fallible {
                    ok: Box::new(Type::Str),
                    err: Box::new(Type::StrView),
                },
                ..ExprInfo::error()
            };
        }

        // Struct constructor: `User(name: ..., age: ...)`
        if self.registry.structs.contains_key(fname) {
            return self.check_struct_ctor(fname, args, span);
        }

        // User function call
        let Some(sig) = self.registry.functions.get(fname).cloned() else {
            self.error(format!("undefined function `{fname}`"), callee.span);
            for arg in args {
                let _ = self.check_expr(&arg.value, None);
            }
            return ExprInfo::error();
        };

        self.check_user_fn_call(&sig, None, args, span)
    }

    /// Checks a call to a declared function. For `object.method(...)`, `receiver` is the object and
    /// what was found out about it, and fills the `self` parameter.
    fn check_user_fn_call(
        &mut self,
        sig: &FnSig,
        receiver: Option<(&'a Expr, ExprInfo)>,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let self_count = usize::from(receiver.is_some());
        if args.len() + self_count != sig.params.len() {
            self.error(
                format!(
                    "function `{}` expects {} argument(s), found {}",
                    sig.name,
                    sig.params.len() - self_count,
                    args.len()
                ),
                span,
            );
            for arg in args {
                let _ = self.check_expr(&arg.value, None);
            }
            return ExprInfo::error();
        }

        let mut arg_infos: Vec<ExprInfo> = Vec::with_capacity(sig.params.len());
        let lock_start = self.scoped_locks.len();
        let arg_span = |i: usize| match i.checked_sub(self_count) {
            Some(j) => args[j].span,
            None => receiver.as_ref().map_or(span, |(object, _)| object.span),
        };
        let arg_spans: Vec<Span> = (0..sig.params.len()).map(arg_span).collect();

        if let Some((object, recv)) = receiver {
            arg_infos.push(self.check_receiver(sig, object, recv));
        }

        for (arg, (pname, pty, _)) in args.iter().zip(&sig.params[self_count..]) {
            if let Some(n) = &arg.name
                && n.name != *pname
            {
                self.error(
                    format!(
                        "argument name `{}` does not match parameter `{pname}`",
                        n.name
                    ),
                    n.span,
                );
            }
            let mut info = self.check_expr(&arg.value, Some(pty));
            self.reject_unhandled_fallible(&info.ty, arg.value.span);
            self.check_assignable_type(pty, &mut info, arg.value.span);

            // Reborrow `&mut T` arguments when passed to a `&mut T` or `&T` (or `&str`) parameter,
            // so `show(u); edit(u)` and `edit(u); edit(u)` work cleanly without consuming `u`!
            let reborrow_mut_param: Option<bool> = match (pty, &info.ty) {
                (
                    Type::Ref {
                        mutable: p_mut,
                        inner: p_in,
                    },
                    Type::Ref {
                        mutable: true,
                        inner: a_in,
                    },
                ) if p_in == a_in && info.place.is_some() => Some(*p_mut),
                (
                    Type::StrView,
                    Type::Ref {
                        mutable: true,
                        inner: a_in,
                    },
                ) if **a_in == Type::Str && info.place.is_some() => Some(false),
                _ => None,
            };

            if let Some(p_mut) = reborrow_mut_param {
                let place = info.place.as_ref().unwrap();
                if p_mut && place.through_immutable_ref {
                    self.error(
                        "cannot borrow as `&mut` through an immutable `&` pointer",
                        arg.value.span,
                    );
                }
                if let Some(r) = place.root {
                    self.check_not_locked(
                        r,
                        p_mut,
                        if p_mut { "mutably borrow" } else { "borrow" },
                        arg.value.span,
                    );
                    info.borrowed_vars.push(BorrowEntry {
                        target: r,
                        mutable: p_mut,
                        span: arg.value.span,
                    });
                }
                // Downgrade locks pushed during the call if freezing `&mut T` -> `&T`.
                if !p_mut {
                    for b in &mut info.borrowed_vars {
                        b.mutable = false;
                    }
                }
            } else {
                self.consume_value(&info, arg.value.span);
            }

            // Lock all borrows held by this argument for the evaluation of all subsequent arguments!
            // Catches `f(&xs[0], grow(&mut xs))`, `f(&x, consume(x))`, `swap(&mut x, &mut x)`.
            for b in &info.borrowed_vars {
                self.scoped_locks.push(ScopedLock {
                    depth: self.block_depth + 1000,
                    entry: *b,
                    in_call: true,
                });
            }

            arg_infos.push(info);
        }

        self.scoped_locks.truncate(lock_start);
        if self_count == 1 {
            self.check_receiver_conflicts(sig, &arg_infos, &arg_spans);
        }

        let ret_ty = match &sig.error_type {
            Some(err_ty) => Type::Fallible {
                ok: Box::new(sig.return_type.clone()),
                err: Box::new(err_ty.clone()),
            },
            None => sig.return_type.clone(),
        };

        // What the call stored comes first: the result can be one of the things it stored.
        for i in 0..sig.params.len() {
            self.record_call_stores(sig, i, &arg_infos, &arg_spans, span);
        }
        let ok = self.result_borrows(sig, &sig.return_type, &sig.return_from, &arg_infos, span);
        let err = match &sig.error_type {
            Some(err_ty) => self.result_borrows(sig, err_ty, &sig.error_from, &arg_infos, span),
            None => ResultBorrows::default(),
        };

        ExprInfo {
            ty: ret_ty,
            value_depth: ok.depth,
            write_depth: ok.write_depth,
            err_depth: err.depth,
            err_borrows: err.borrows,
            borrowed_vars: ok.borrows,
            place: None,
            diverges: false,
            beyond_depth: None,
        }
    }

    /// Works out what the `self` parameter gets when `object.method(...)` is called.
    ///
    /// `&self` and `&mut self` borrow the object, so the call reads as if `&` or `&mut` had been
    /// written. The object can still be read while the other arguments are worked out, which is
    /// what makes `cart.add(cart.total())` work.
    fn check_receiver(&mut self, sig: &FnSig, object: &'a Expr, recv: ExprInfo) -> ExprInfo {
        let span = object.span;
        let method = sig.name.rsplit('.').next().unwrap_or(&sig.name);
        let self_ty = sig.params[0].1.clone();
        let Type::Ref { mutable, .. } = self_ty else {
            // `self` by value: the method takes the object.
            if matches!(recv.ty, Type::Ref { .. }) {
                self.error(
                    format!(
                        "`.{method}()` takes `self` by value, but this is only a pointer to it (use `.copy()` to give it a copy)"
                    ),
                    span,
                );
                return ExprInfo::error();
            }
            self.consume_value(&recv, span);
            self.lock_for_call(&recv.borrowed_vars);
            return recv;
        };

        // A `&T` can be passed along as it is.
        if !mutable && matches!(recv.ty, Type::Ref { mutable: false, .. }) {
            self.lock_for_call(&recv.borrowed_vars);
            return ExprInfo {
                ty: self_ty,
                place: None,
                ..recv
            };
        }

        let (_, place) = self.auto_deref_place(&recv);
        let mut borrowed_vars: Vec<BorrowEntry> = recv
            .borrowed_vars
            .iter()
            .map(|b| BorrowEntry {
                mutable: b.mutable && mutable,
                span,
                ..*b
            })
            .collect();
        self.lock_for_call(&borrowed_vars);

        let (value_depth, write_depth) = match &place {
            Some(p) => {
                if mutable && !p.mutable {
                    let why = match p.root {
                        _ if p.through_immutable_ref => {
                            "and this is behind an immutable `&` pointer".to_string()
                        }
                        Some(r) => format!(
                            "so `{}` has to be declared with `let mut`",
                            self.vars[r].name
                        ),
                        None => "so the value has to be stored with `let mut` first".to_string(),
                    };
                    self.error(format!("`.{method}()` changes `self`, {why}"), span);
                }
                if let Some(r) = p.root {
                    let action = if mutable { "mutably borrow" } else { "borrow" };
                    self.check_not_locked(r, mutable, action, span);
                    borrowed_vars.push(BorrowEntry {
                        target: r,
                        mutable,
                        span,
                    });
                }
                self.push_two_phase_read_locks(p, span);
                (p.place_depth.max(recv.value_depth), p.write_depth)
            }
            None => {
                if mutable {
                    self.error(
                        format!(
                            "`.{method}()` changes `self`, so the value has to be stored with `let mut` first"
                        ),
                        span,
                    );
                }
                (self.block_depth + 1, usize::MAX)
            }
        };

        ExprInfo {
            ty: self_ty,
            beyond_depth: Some(recv.value_depth),
            value_depth,
            write_depth,
            borrowed_vars,
            ..ExprInfo::error()
        }
    }

    /// Keeps `borrows` locked until the call's arguments have all been worked out.
    fn lock_for_call(&mut self, borrows: &[BorrowEntry]) {
        for b in borrows {
            self.scoped_locks.push(ScopedLock {
                depth: self.block_depth + 1000,
                entry: *b,
                in_call: true,
            });
        }
    }

    /// The object was only locked for reading while the arguments were worked out. Once the method
    /// runs, no argument may still borrow something that `self` can change.
    fn check_receiver_conflicts(&mut self, sig: &FnSig, infos: &[ExprInfo], spans: &[Span]) {
        for (j, info) in infos.iter().enumerate().skip(1) {
            let clash = infos[0].borrowed_vars.iter().find_map(|a| {
                let b = info.borrowed_vars.iter().find(|b| b.target == a.target)?;
                let conflict = (a.mutable || b.mutable)
                    && self.stand_in_param(a.target).is_none()
                    && self.registry.can_point_into(&info.ty, &self.vars[a.target].ty);
                conflict.then_some(a.target)
            });
            if let Some(target) = clash {
                let method = sig.name.rsplit('.').next().unwrap_or(&sig.name);
                let name = self.vars[target].name.clone();
                self.error(
                    format!(
                        "cannot borrow `{name}` here: `.{method}()` can change it during the call"
                    ),
                    spans[j],
                );
            }
        }
    }

    /// What a value of type `holder` can borrow through one argument, and how long that lives.
    /// `None` if the types rule it out.
    fn borrows_through(
        &self,
        holder: &Type,
        param_ty: &Type,
        info: &ExprInfo,
        span: Span,
    ) -> Option<(usize, Vec<BorrowEntry>)> {
        if !self.registry.output_can_borrow_from(holder, param_ty) {
            return None;
        }
        let borrows = info
            .borrowed_vars
            .iter()
            .filter(|b| {
                self.stand_in_param(b.target).is_some()
                    || self
                        .registry
                        .can_point_into(holder, &self.vars[b.target].ty)
            })
            .map(|b| BorrowEntry { span, ..*b })
            .collect();
        // A `&Parser` whose own memory the holder can't point into only passes on what the parser
        // itself borrows, which can live longer than the parser.
        let depth = match (param_ty, info.beyond_depth) {
            (Type::Ref { inner, .. }, Some(beyond))
                if !self.registry.can_point_into(holder, inner) =>
            {
                beyond
            }
            _ => info.value_depth,
        };
        Some((depth, borrows))
    }

    /// What a call's result (or error) borrows, given the sources written after its type.
    fn result_borrows(
        &self,
        sig: &FnSig,
        ty: &Type,
        written: &[FromSource],
        infos: &[ExprInfo],
        span: Span,
    ) -> ResultBorrows {
        let mut out = ResultBorrows::default();
        for source in sig.result_sources(written) {
            let info = &infos[source.param];
            let param_ty = &sig.params[source.param].1;
            if let Some((depth, borrows)) = self.borrows_through(ty, param_ty, info, span) {
                out.depth = out.depth.max(depth);
                out.write_depth = out.write_depth.min(info.write_depth);
                out.borrows.extend(borrows);
            }
        }
        out
    }

    /// Records what a call may have stored through one of its `&mut` arguments: borrows from the
    /// parameters named in its `from`, and borrows moved between the argument's own targets.
    fn record_call_stores(
        &mut self,
        sig: &FnSig,
        param: usize,
        infos: &[ExprInfo],
        spans: &[Span],
        span: Span,
    ) {
        let stores = self.registry.mut_ref_inner_types(&sig.params[param].1);
        if !stores.iter().any(|u| self.registry.contains_borrow(u)) {
            return;
        }
        let targets = self.reachable_mut_targets(&infos[param]);
        self.share_borrows_between(sig, &targets, spans[param]);

        let mut max_depth = infos[param].write_depth;
        for &t in &targets {
            max_depth = max_depth.min(self.write_limit(t));
        }
        for source in &sig.param_from[param] {
            let info = &infos[source.param];
            let source_ty = &sig.params[source.param].1;
            for u in &stores {
                let Some((depth, borrows)) = self.borrows_through(u, source_ty, info, span) else {
                    continue;
                };
                if depth > max_depth {
                    let label = targets
                        .first()
                        .or_else(|| infos[param].place.as_ref().and_then(|p| p.root.as_ref()))
                        .map_or("parameter", |&id| self.vars[id].name.as_str());
                    self.error(
                        format!(
                            "call to `{}` may store a shorter-lived borrow into outer variable `{label}`",
                            sig.name
                        ),
                        spans[source.param],
                    );
                }
                for &t in &targets {
                    self.store_borrows_in(t, depth, &borrows, spans[source.param]);
                }
                if max_depth == 0 {
                    self.keep_borrows_for_caller(&borrows);
                }
            }
        }
    }

    /// The shortest-lived data that may be stored through or in `id`.
    fn write_limit(&self, id: VarId) -> usize {
        let var = &self.vars[id];
        if matches!(var.ty, Type::Ref { mutable: true, .. }) {
            var.write_depth
        } else {
            var.declared_depth
        }
    }

    fn store_borrows_in(&mut self, id: VarId, depth: usize, borrows: &[BorrowEntry], span: Span) {
        if let Some(param) = self.stand_in_param(id) {
            self.check_store_in_param(param, borrows, span);
            return;
        }
        let var = &mut self.vars[id];
        var.value_depth = var.value_depth.max(depth);
        var.holds_borrows.extend(borrows);
    }

    /// One argument can hold several `&mut` pointers, like `Pair(a: &mut xs, b: &mut ys)`. The
    /// function can then move a borrow from one to the other, so each may now hold what any of
    /// them held.
    fn share_borrows_between(&mut self, sig: &FnSig, targets: &[VarId], span: Span) {
        if targets.len() < 2 {
            return;
        }
        let before: Vec<(VarId, Type, usize, Vec<BorrowEntry>)> = targets
            .iter()
            .map(|&t| {
                let var = &self.vars[t];
                let mut holds = var.holds_borrows.clone();
                if self.stand_in_param(t).is_some() {
                    holds.push(BorrowEntry {
                        target: t,
                        mutable: false,
                        span,
                    });
                }
                (t, var.ty.clone(), var.value_depth, holds)
            })
            .collect();
        for &to in targets {
            let to_ty = self.vars[to].ty.clone();
            let limit = self.write_limit(to);
            for (from, from_ty, value_depth, holds) in &before {
                if *from == to || !self.registry.output_can_borrow_from(&to_ty, from_ty) {
                    continue;
                }
                let moved: Vec<BorrowEntry> = holds
                    .iter()
                    .filter(|b| b.target != to)
                    .filter(|b| match self.stand_in_param(b.target) {
                        Some(_) => true,
                        None => self
                            .registry
                            .can_point_into(&to_ty, &self.vars[b.target].ty),
                    })
                    .map(|b| BorrowEntry { span, ..*b })
                    .collect();
                // Items of a temporary list have a depth but no variable to point at.
                let depth_of = |b: &BorrowEntry| self.vars[b.target].declared_depth;
                let explained = holds.iter().map(depth_of).max().unwrap_or(0);
                let mut depth = moved.iter().map(depth_of).max().unwrap_or(0);
                if *value_depth > explained {
                    depth = *value_depth;
                }
                if depth > limit {
                    self.error(
                        format!(
                            "call to `{}` may move a shorter-lived borrow from `{}` into outer variable `{}`",
                            sig.name, self.vars[*from].name, self.vars[to].name
                        ),
                        span,
                    );
                }
                self.store_borrows_in(to, depth, &moved, span);
                if limit == 0 {
                    self.keep_borrows_for_caller(&moved);
                }
            }
        }
    }

    /// Every variable a call can change through the `&mut` pointers held by one argument.
    fn reachable_mut_targets(&self, info: &ExprInfo) -> Vec<VarId> {
        let mut targets: Vec<VarId> = Vec::new();
        let mut stack: Vec<VarId> = info
            .borrowed_vars
            .iter()
            .filter(|b| b.mutable)
            .map(|b| b.target)
            .collect();
        if let Some(p) = &info.place
            && let Some(r) = p.root
            && let Some(var) = self.vars.get(r)
            && !matches!(var.ty, Type::Ref { .. })
        {
            stack.push(r);
        }
        while let Some(v) = stack.pop() {
            if targets.contains(&v) {
                continue;
            }
            let Some(var) = self.vars.get(v) else {
                continue;
            };
            targets.push(v);
            for b in &var.holds_borrows {
                if b.mutable && !targets.contains(&b.target) {
                    stack.push(b.target);
                }
            }
        }
        targets
    }

    fn check_struct_ctor(&mut self, name: &str, args: &'a [CallArg], span: Span) -> ExprInfo {
        let def = self.registry.structs.get(name).cloned().unwrap();
        let all_named = args.iter().all(|a| a.name.is_some());
        let all_positional = args.iter().all(|a| a.name.is_none());

        if !args.is_empty() && !all_named && !all_positional {
            self.error(
                format!("cannot mix positional and named arguments when constructing `{name}`"),
                span,
            );
            return ExprInfo::error();
        }

        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.scoped_locks.len();

        if all_positional {
            if args.len() != def.fields.len() {
                self.error(
                    format!(
                        "struct `{name}` has {} field(s), found {} argument(s)",
                        def.fields.len(),
                        args.len()
                    ),
                    span,
                );
                return ExprInfo::error();
            }
            for (arg, (_, fty, _)) in args.iter().zip(&def.fields) {
                let mut info = self.check_expr(&arg.value, Some(fty));
                self.reject_unhandled_fallible(&info.ty, arg.value.span);
                self.check_assignable_type(fty, &mut info, arg.value.span);
                self.consume_value(&info, arg.value.span);
                for b in &info.borrowed_vars {
                    self.scoped_locks.push(ScopedLock {
                        depth: self.block_depth + 1000,
                        entry: *b,
                        in_call: true,
                    });
                }
                max_depth = max_depth.max(info.value_depth);
                min_write_depth = min_write_depth.min(info.write_depth);
                borrows.extend(info.borrowed_vars);
            }
        } else {
            let mut provided = HashSet::new();
            for arg in args {
                let fname = &arg.name.as_ref().unwrap().name;
                if !provided.insert(fname.clone()) {
                    self.error(
                        format!("duplicate field `{fname}` in `{name}` constructor"),
                        arg.span,
                    );
                    continue;
                }
                if let Some((_, fty, _)) = def.fields.iter().find(|(n, _, _)| n == fname) {
                    let mut info = self.check_expr(&arg.value, Some(fty));
                    self.reject_unhandled_fallible(&info.ty, arg.value.span);
                    self.check_assignable_type(fty, &mut info, arg.value.span);
                    self.consume_value(&info, arg.value.span);
                    for b in &info.borrowed_vars {
                        self.scoped_locks.push(ScopedLock {
                            depth: self.block_depth + 1000,
                            entry: *b,
                            in_call: true,
                        });
                    }
                    max_depth = max_depth.max(info.value_depth);
                    min_write_depth = min_write_depth.min(info.write_depth);
                    borrows.extend(info.borrowed_vars);
                } else {
                    self.error(format!("struct `{name}` has no field `{fname}`"), arg.span);
                    let _ = self.check_expr(&arg.value, None);
                }
            }
            for (fname, _, _) in &def.fields {
                if !provided.contains(fname) {
                    self.error(
                        format!("missing field `{fname}` in `{name}` constructor"),
                        span,
                    );
                }
            }
        }

        self.scoped_locks.truncate(lock_start);

        ExprInfo {
            ty: Type::Struct(name.to_string()),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    fn check_enum_ctor(
        &mut self,
        ename: &str,
        variant: &Ident,
        args: &'a [CallArg],
        span: Span,
    ) -> ExprInfo {
        let edef = self.registry.enums.get(ename).cloned().unwrap();
        let Some(vdef) = edef.variants.iter().find(|v| v.name == variant.name) else {
            self.error(
                format!("enum `{ename}` has no variant `{}`", variant.name),
                variant.span,
            );
            return ExprInfo::error();
        };

        if args.len() != vdef.fields.len() {
            self.error(
                format!(
                    "variant `{ename}.{}` expects {} argument(s), found {}",
                    variant.name,
                    vdef.fields.len(),
                    args.len()
                ),
                span,
            );
            return ExprInfo::error();
        }

        let mut max_depth = 0usize;
        let mut min_write_depth = usize::MAX;
        let mut borrows = Vec::new();
        let lock_start = self.scoped_locks.len();

        for (arg, (fname, fty, _)) in args.iter().zip(&vdef.fields) {
            if let Some(n) = &arg.name
                && fname.as_deref() != Some(n.name.as_str())
            {
                self.error(
                    format!("argument name `{}` does not match variant field", n.name),
                    n.span,
                );
            }
            let mut info = self.check_expr(&arg.value, Some(fty));
            self.reject_unhandled_fallible(&info.ty, arg.value.span);
            self.check_assignable_type(fty, &mut info, arg.value.span);
            self.consume_value(&info, arg.value.span);
            for b in &info.borrowed_vars {
                self.scoped_locks.push(ScopedLock {
                    depth: self.block_depth + 1000,
                    entry: *b,
                    in_call: true,
                });
            }
            max_depth = max_depth.max(info.value_depth);
            min_write_depth = min_write_depth.min(info.write_depth);
            borrows.extend(info.borrowed_vars);
        }

        self.scoped_locks.truncate(lock_start);

        ExprInfo {
            ty: Type::Enum(ename.to_string()),
            value_depth: max_depth,
            write_depth: min_write_depth,
            borrowed_vars: borrows,
            ..ExprInfo::error()
        }
    }

    fn auto_deref_place(&self, obj: &ExprInfo) -> (Type, Option<PlaceInfo>) {
        let mut cur_ty = obj.ty.clone();
        let mut place = obj.place.clone();
        while let Type::Ref { mutable, inner } = cur_ty {
            cur_ty = *inner;
            let through_imm = place
                .as_ref()
                .is_some_and(|p| p.through_immutable_ref)
                || !mutable;
            let mut_targets: Vec<VarId> = obj
                .borrowed_vars
                .iter()
                .filter(|b| b.mutable)
                .map(|b| b.target)
                .collect();
            let prev_key_borrows = place
                .as_ref()
                .map(|p| p.key_borrows.clone())
                .unwrap_or_default();
            place = Some(PlaceInfo {
                root: place.as_ref().and_then(|p| p.root),
                kind: PlaceKind::ThroughDeref,
                mutable: mutable && !through_imm,
                through_immutable_ref: through_imm,
                place_depth: obj.value_depth,
                write_depth: obj.write_depth,
                mut_targets,
                key_borrows: prev_key_borrows,
            });
        }
        (cur_ty, place)
    }

    /// Computes borrow depth and borrows when taking a view/borrow from a method receiver `recv`
    /// (distinguishing already-borrowed `StrView`/`&T` from owned `Str`/`List`/`Map` and temporaries).
    fn receiver_borrow_info(&self, recv: &ExprInfo, span: Span) -> (usize, Vec<BorrowEntry>) {
        // Already a `&str` view or `&T`/`&mut T` ref: inherits pointee depth and underlying borrows
        // without locking the local view variable itself (so `v = v.trim()` works cleanly!).
        if recv.ty == Type::StrView {
            return (recv.value_depth, recv.borrowed_vars.clone());
        }
        if matches!(recv.ty, Type::Ref { .. }) {
            let mut borrows = recv.borrowed_vars.clone();
            if let Some(p) = &recv.place
                && let Some(r) = p.root
                && matches!(recv.ty, Type::Ref { mutable: true, .. })
            {
                borrows.push(BorrowEntry {
                    target: r,
                    mutable: false,
                    span,
                });
            }
            return (recv.value_depth, borrows);
        }

        // Owned `str`, `[T]`, `[T; N]`, `[K: V]`:
        if let Some(p) = &recv.place {
            let mut borrows = recv.borrowed_vars.clone();
            if let Some(r) = p.root {
                borrows.push(BorrowEntry {
                    target: r,
                    mutable: false,
                    span,
                });
            }
            (p.place_depth.max(recv.value_depth), borrows)
        } else {
            // Temporary owned `str` / `[T]` / `[T; N]` / `[K: V]`:
            (self.block_depth + 1, recv.borrowed_vars.clone())
        }
    }

    fn check_method_call(
        &mut self,
        object: &'a Expr,
        method: &Ident,
        args: &'a [CallArg],
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let _ = expected;

        let recv = self.check_expr(object, None);
        self.reject_unhandled_fallible(&recv.ty, object.span);
        if recv.ty.is_error() {
            return ExprInfo::error();
        }

        if let Some(sig) = self.registry.method(&recv.ty, &method.name).cloned() {
            if sig.has_self {
                return self.check_user_fn_call(&sig, Some((object, recv)), args, span);
            }
            self.error(
                format!(
                    "`{}` doesn't take `self`: call it as `{}(...)`",
                    method.name, sig.name
                ),
                method.span,
            );
            return ExprInfo::error();
        }

        // Optional methods: `.take()`, `.is_some()`, `.is_none()`, `.copy()`.
        if let Type::Optional(inner) = &recv.ty {
            match method.name.as_str() {
                "take" => {
                    if !args.is_empty() {
                        self.error("`.take()` takes no arguments", span);
                    }
                    let mut moved_borrows = recv.borrowed_vars.clone();
                    if let Some(place) = &recv.place {
                        if !place.mutable {
                            self.error(
                                "`.take()` requires a mutable place (`let mut` or `&mut`)",
                                object.span,
                            );
                        }
                        if let Some(r) = place.root {
                            self.check_not_locked(r, true, "take from", span);
                            if place.kind == PlaceKind::DirectVar {
                                moved_borrows = std::mem::take(&mut self.vars[r].holds_borrows);
                            }
                        }
                    } else {
                        self.error("`.take()` requires a mutable place", object.span);
                    }
                    let (taken_depth, taken_write_depth, moved_borrows) =
                        if self.registry.contains_borrow(inner) {
                            (recv.value_depth, recv.write_depth, moved_borrows)
                        } else {
                            (0, usize::MAX, Vec::new())
                        };
                    return ExprInfo {
                        ty: Type::Optional(inner.clone()),
                        value_depth: taken_depth,
                        write_depth: taken_write_depth,
                        borrowed_vars: moved_borrows,
                        ..ExprInfo::error()
                    };
                }
                "is_some" | "is_none" => {
                    if !args.is_empty() {
                        self.error(format!("`.{}()` takes no arguments", method.name), span);
                    }
                    return ExprInfo::primitive(Type::Bool);
                }
                "copy" => {}
                _ => {
                    self.error(
                        format!(
                            "cannot call `.{}()` directly on optional `{}`; handle `none` with `else` first",
                            method.name, recv.ty
                        ),
                        method.span,
                    );
                    return ExprInfo::error();
                }
            }
        }

        // Universal `.copy()`
        if method.name == "copy" {
            if !args.is_empty() {
                self.error("`.copy()` takes no arguments", span);
            }
            if !self.registry.can_explicit_copy(&recv.ty) {
                self.error(
                    format!(
                        "cannot call `.copy()` on `{}` (exclusive `&mut` pointers cannot be copied)",
                        recv.ty
                    ),
                    span,
                );
                return ExprInfo::error();
            }
            let out_ty = match &recv.ty {
                Type::StrView => Type::Str,
                Type::Ref {
                    mutable: false,
                    inner,
                } => (**inner).clone(),
                other => other.clone(),
            };

            // If the copied output type STILL contains borrows (e.g. `UserView` or `[&str]`),
            // `.copy()` only clones the wrapper — the inner borrows STILL point to `recv`'s target!
            let (final_depth, final_borrows) = if self.registry.contains_borrow(&out_ty) {
                (recv.value_depth, recv.borrowed_vars)
            } else {
                (0, Vec::new())
            };

            return ExprInfo {
                ty: out_ty,
                value_depth: final_depth,
                borrowed_vars: final_borrows,
                ..ExprInfo::error()
            };
        }

        let (base_ty, deref_place) = self.auto_deref_place(&recv);
        let can_mutate_recv = deref_place
            .as_ref()
            .is_some_and(|p| p.mutable && !p.through_immutable_ref);
        let (recv_borrow_depth, recv_borrows) = self.receiver_borrow_info(&recv, span);

        match base_ty {
            Type::Float(_) => match method.name.as_str() {
                "is_nan" | "is_inf" | "is_finite" => {
                    if !args.is_empty() {
                        self.error(format!("`.{}()` takes no arguments", method.name), span);
                    }
                    ExprInfo::primitive(Type::Bool)
                }
                _ => {
                    self.error(
                        format!("type `{}` has no method `{}`", recv.ty, method.name),
                        method.span,
                    );
                    ExprInfo::error()
                }
            },

            Type::Str | Type::StrView => match method.name.as_str() {
                "len" => {
                    if !args.is_empty() {
                        self.error("`.len()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    if !args.is_empty() {
                        self.error("`.is_empty()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Bool)
                }
                "trim" => {
                    if !args.is_empty() {
                        self.error("`.trim()` takes no arguments", span);
                    }
                    ExprInfo {
                        ty: Type::StrView,
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                "lines" => {
                    if !args.is_empty() {
                        self.error("`.lines()` takes no arguments", span);
                    }
                    ExprInfo {
                        ty: Type::List(Box::new(Type::StrView)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                "slice" => {
                    if args.len() != 2 {
                        self.error("`.slice(start, end)` expects 2 arguments", span);
                        return ExprInfo::error();
                    }
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    for a in args {
                        let ai = self.check_expr(&a.value, Some(&Type::Int(IntType::Usize)));
                        self.reject_unhandled_fallible(&ai.ty, a.value.span);
                        if !ai.ty.is_error() && !ai.ty.is_int() {
                            self.error(
                                format!("`.slice` index must be an integer, found `{}`", ai.ty),
                                a.span,
                            );
                        }
                    }
                    self.pop_locks(lock_count);
                    ExprInfo {
                        ty: Type::Optional(Box::new(Type::StrView)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                _ => {
                    self.error(
                        format!("type `{}` has no method `{}`", recv.ty, method.name),
                        method.span,
                    );
                    ExprInfo::error()
                }
            },

            Type::List(elem_ty) => match method.name.as_str() {
                "len" => {
                    if !args.is_empty() {
                        self.error("`.len()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    if !args.is_empty() {
                        self.error("`.is_empty()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Bool)
                }
                "push" => {
                    if !can_mutate_recv {
                        self.error("cannot call `.push()` on an immutable list", object.span);
                    }
                    if let Some(p) = &deref_place
                        && let Some(r) = p.root
                    {
                        self.check_not_locked(r, true, "push into", span);
                    }
                    if args.len() != 1 || args[0].name.is_some() {
                        self.error("`.push(item)` expects 1 positional argument", span);
                        return ExprInfo::void();
                    }
                    // Two-phase read-only lock during argument evaluation:
                    // blocks `xs.push(grow(&mut xs))` and `t.kids.push(t)` while allowing `xs.push(xs.len() as int)` and `xs.push(xs[0])`!
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    let mut item = self.check_expr(&args[0].value, Some(&elem_ty));
                    self.reject_unhandled_fallible(&item.ty, args[0].value.span);
                    self.check_assignable_type(&elem_ty, &mut item, args[0].value.span);
                    self.consume_value(&item, args[0].value.span);
                    self.pop_locks(lock_count);

                    if let Some(p) = &deref_place {
                        // Reject pushing a borrow of `xs` into `xs` itself (reallocation would dangle it).
                        let targets = self.collect_write_targets(p);
                        for b in &item.borrowed_vars {
                            if self.stand_in_param(b.target).is_some() {
                                continue;
                            }
                            if targets.contains(&b.target) || p.root == Some(b.target) {
                                let rname = self.vars[b.target].name.clone();
                                self.error(
                                    format!(
                                        "cannot push a borrow of `{rname}` into `{rname}` itself"
                                    ),
                                    args[0].span,
                                );
                            }
                        }
                        self.record_place_write(p, &item, args[0].span, "push");
                    }
                    ExprInfo::void()
                }
                "pop" => {
                    if !can_mutate_recv {
                        self.error("cannot call `.pop()` on an immutable list", object.span);
                    }
                    if let Some(p) = &deref_place
                        && let Some(r) = p.root
                    {
                        self.check_not_locked(r, true, "pop from", span);
                    }
                    if !args.is_empty() {
                        self.error("`.pop()` takes no arguments", span);
                    }
                    let (popped_depth, popped_write_depth, popped_borrows) =
                        if self.registry.contains_borrow(&elem_ty) {
                            (recv.value_depth, recv.write_depth, recv.borrowed_vars)
                        } else {
                            (0, usize::MAX, Vec::new())
                        };
                    ExprInfo {
                        ty: Type::Optional(elem_ty),
                        value_depth: popped_depth,
                        write_depth: popped_write_depth,
                        borrowed_vars: popped_borrows,
                        ..ExprInfo::error()
                    }
                }
                "get" => {
                    if args.len() != 1 || args[0].name.is_some() {
                        self.error("`.get(index)` expects 1 positional argument", span);
                        return ExprInfo::error();
                    }
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    let idx = self.check_expr(&args[0].value, Some(&Type::Int(IntType::Usize)));
                    self.pop_locks(lock_count);
                    self.reject_unhandled_fallible(&idx.ty, args[0].value.span);
                    if !idx.ty.is_error() && !idx.ty.is_int() {
                        self.error(
                            format!("list index must be an integer, found `{}`", idx.ty),
                            args[0].span,
                        );
                    }
                    let ref_ty = Type::make_ref(false, *elem_ty);
                    ExprInfo {
                        ty: Type::Optional(Box::new(ref_ty)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                _ => {
                    self.error(
                        format!("list type `[{}]` has no method `{}`", elem_ty, method.name),
                        method.span,
                    );
                    ExprInfo::error()
                }
            },

            Type::Array(elem_ty, len) => match method.name.as_str() {
                "len" => {
                    if !args.is_empty() {
                        self.error("`.len()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    if !args.is_empty() {
                        self.error("`.is_empty()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Bool)
                }
                "get" => {
                    if args.len() != 1 || args[0].name.is_some() {
                        self.error("`.get(index)` expects 1 positional argument", span);
                        return ExprInfo::error();
                    }
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    let idx = self.check_expr(&args[0].value, Some(&Type::Int(IntType::Usize)));
                    self.pop_locks(lock_count);
                    self.reject_unhandled_fallible(&idx.ty, args[0].value.span);
                    if !idx.ty.is_error() && !idx.ty.is_int() {
                        self.error(
                            format!("array index must be an integer, found `{}`", idx.ty),
                            args[0].span,
                        );
                    }
                    let ref_ty = Type::make_ref(false, *elem_ty);
                    ExprInfo {
                        ty: Type::Optional(Box::new(ref_ty)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                _ => {
                    let hint = if matches!(method.name.as_str(), "push" | "pop") {
                        " (fixed arrays cannot change size)"
                    } else {
                        ""
                    };
                    self.error(
                        format!(
                            "fixed array type `[{elem_ty}; {len}]` has no method `{}`{hint}",
                            method.name
                        ),
                        method.span,
                    );
                    ExprInfo::error()
                }
            },

            Type::Map(k_ty, v_ty) => match method.name.as_str() {
                "len" => {
                    if !args.is_empty() {
                        self.error("`.len()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Int(IntType::Usize))
                }
                "is_empty" => {
                    if !args.is_empty() {
                        self.error("`.is_empty()` takes no arguments", span);
                    }
                    ExprInfo::primitive(Type::Bool)
                }
                "contains" => {
                    if args.len() != 1 {
                        self.error("`.contains(key)` expects 1 argument", span);
                        return ExprInfo::error();
                    }
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    self.check_map_lookup_key(&k_ty, &args[0].value, args[0].span);
                    self.pop_locks(lock_count);
                    ExprInfo::primitive(Type::Bool)
                }
                "get" => {
                    if args.len() != 1 {
                        self.error("`.get(key)` expects 1 argument", span);
                        return ExprInfo::error();
                    }
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    self.check_map_lookup_key(&k_ty, &args[0].value, args[0].span);
                    self.pop_locks(lock_count);
                    let ref_ty = Type::make_ref(false, *v_ty);
                    ExprInfo {
                        ty: Type::Optional(Box::new(ref_ty)),
                        value_depth: recv_borrow_depth,
                        borrowed_vars: recv_borrows,
                        ..ExprInfo::error()
                    }
                }
                "remove" => {
                    if !can_mutate_recv {
                        self.error("cannot call `.remove()` on an immutable map", object.span);
                    }
                    if let Some(p) = &deref_place
                        && let Some(r) = p.root
                    {
                        self.check_not_locked(r, true, "remove from", span);
                    }
                    if args.len() != 1 {
                        self.error("`.remove(key)` expects 1 argument", span);
                        return ExprInfo::error();
                    }
                    let lock_count = deref_place
                        .as_ref()
                        .map(|p| self.push_two_phase_read_locks(p, span))
                        .unwrap_or(0);
                    self.check_map_lookup_key(&k_ty, &args[0].value, args[0].span);
                    self.pop_locks(lock_count);
                    let (removed_depth, removed_write_depth, removed_borrows) =
                        if self.registry.contains_borrow(&v_ty) {
                            (recv.value_depth, recv.write_depth, recv.borrowed_vars)
                        } else {
                            (0, usize::MAX, Vec::new())
                        };
                    ExprInfo {
                        ty: Type::Optional(v_ty),
                        value_depth: removed_depth,
                        write_depth: removed_write_depth,
                        borrowed_vars: removed_borrows,
                        ..ExprInfo::error()
                    }
                }
                _ => {
                    self.error(
                        format!(
                            "map type `[{k_ty}: {v_ty}]` has no method `{}`",
                            method.name
                        ),
                        method.span,
                    );
                    ExprInfo::error()
                }
            },

            _ => {
                let is_field = matches!(&base_ty, Type::Struct(s) if self.registry.structs.get(s)
                    .is_some_and(|d| d.fields.iter().any(|(n, _, _)| *n == method.name)));
                let hint = if is_field {
                    " (it's a field: leave out the `()`)"
                } else {
                    ""
                };
                self.error(
                    format!("type `{}` has no method `{}`{hint}", recv.ty, method.name),
                    method.span,
                );
                ExprInfo::error()
            }
        }
    }

    /// Checks a map lookup key (`contains`, `get`, `remove`, read/update `m[k]`).
    /// For `[str: V]` maps, accepts both `str` and `&str` (zero allocation, matching Rust).
    fn check_map_lookup_key(&mut self, k_ty: &Type, key_expr: &'a Expr, span: Span) -> Vec<BorrowEntry> {
        if *k_ty == Type::Str {
            let mut ki = self.check_expr(key_expr, None);
            self.reject_unhandled_fallible(&ki.ty, key_expr.span);
            if ki.ty.is_error()
                || ki.ty.is_never()
                || ki.ty == Type::Str
                || ki.ty == Type::StrView
                || matches!(&ki.ty, Type::Ref { inner, .. } if **inner == Type::Str)
            {
                return Self::key_borrows(&ki, span);
            }
            self.check_assignable_type(&Type::StrView, &mut ki, span);
            Self::key_borrows(&ki, span)
        } else {
            let mut ki = self.check_expr(key_expr, Some(k_ty));
            self.reject_unhandled_fallible(&ki.ty, key_expr.span);
            self.check_assignable_type(k_ty, &mut ki, span);
            Self::key_borrows(&ki, span)
        }
    }

    fn key_borrows(ki: &ExprInfo, span: Span) -> Vec<BorrowEntry> {
        let mut out = ki.borrowed_vars.clone();
        if let Some(p) = &ki.place {
            out.extend(p.key_borrows.iter().copied());
            if ki.ty == Type::Str
                && let Some(r) = p.root
            {
                out.push(BorrowEntry {
                    target: r,
                    mutable: false,
                    span,
                });
            }
        }
        out
    }

    fn check_field_access(&mut self, object: &'a Expr, field: &Ident, span: Span) -> ExprInfo {
        // 1. Numeric type constants & unit enum variants
        if let ExprKind::Ident(type_name) = &object.kind
            && self.lookup_var(type_name).is_none()
        {
            if let Some(it) = IntType::from_name(type_name) {
                return match field.name.as_str() {
                    "min" | "max" => ExprInfo::primitive(Type::Int(it)),
                    _ => {
                        self.error(
                            format!("integer type `{type_name}` has no constant `{}`", field.name),
                            field.span,
                        );
                        ExprInfo::error()
                    }
                };
            }
            if let Some(ft) = FloatType::from_name(type_name) {
                return match field.name.as_str() {
                    "min" | "max" | "inf" | "nan" => ExprInfo::primitive(Type::Float(ft)),
                    _ => {
                        self.error(
                            format!("float type `{type_name}` has no constant `{}`", field.name),
                            field.span,
                        );
                        ExprInfo::error()
                    }
                };
            }
            if let Some(edef) = self.registry.enums.get(type_name) {
                if let Some(vdef) = edef.variants.iter().find(|v| v.name == field.name) {
                    if !vdef.fields.is_empty() {
                        self.error(
                            format!(
                                "enum variant `{type_name}.{}` requires {} argument(s)",
                                field.name,
                                vdef.fields.len()
                            ),
                            span,
                        );
                        return ExprInfo::error();
                    }
                    return ExprInfo::primitive(Type::Enum(type_name.clone()));
                }
                self.error(
                    format!("enum `{type_name}` has no variant `{}`", field.name),
                    field.span,
                );
                return ExprInfo::error();
            }
        }

        let obj = self.check_expr(object, None);
        self.reject_unhandled_fallible(&obj.ty, object.span);
        if obj.ty.is_error() {
            return ExprInfo::error();
        }

        if matches!(obj.ty, Type::Optional(_)) {
            self.error(
                format!(
                    "cannot access field `.{}` on optional `{}`; handle `none` with `else` first",
                    field.name, obj.ty
                ),
                field.span,
            );
            return ExprInfo::error();
        }

        let (cur_ty, place) = self.auto_deref_place(&obj);

        let Type::Struct(sname) = cur_ty else {
            self.error(
                format!("type `{}` has no field `{}`", obj.ty, field.name),
                field.span,
            );
            return ExprInfo::error();
        };

        let Some(sdef) = self.registry.structs.get(&sname) else {
            return ExprInfo::error();
        };
        let Some((_, fty, _)) = sdef.fields.iter().find(|(n, _, _)| n == &field.name) else {
            let hint = if self.registry.functions.contains_key(&format!("{sname}.{}", field.name)) {
                format!(" (it's a method: call it with `.{}()`)", field.name)
            } else {
                String::new()
            };
            self.error(
                format!("struct `{sname}` has no field `{}`{hint}", field.name),
                field.span,
            );
            return ExprInfo::error();
        };

        let field_place = match place {
            Some(mut p) => {
                if p.kind == PlaceKind::DirectVar {
                    p.kind = PlaceKind::ThroughField;
                }
                Some(p)
            }
            None => Some(PlaceInfo {
                root: None,
                kind: PlaceKind::ThroughField,
                mutable: false,
                through_immutable_ref: false,
                place_depth: self.block_depth + 1,
                write_depth: usize::MAX,
                mut_targets: Vec::new(),
                key_borrows: Vec::new(),
            }),
        };

        ExprInfo {
            ty: fty.clone(),
            value_depth: obj.value_depth,
            write_depth: obj.write_depth,
            borrowed_vars: obj.borrowed_vars,
            place: field_place,
            ..ExprInfo::error()
        }
    }

    fn check_index(&mut self, object: &'a Expr, index: &'a Expr, span: Span) -> ExprInfo {
        let obj = self.check_expr(object, None);
        self.reject_unhandled_fallible(&obj.ty, object.span);
        if obj.ty.is_error() {
            return ExprInfo::error();
        }

        if matches!(obj.ty, Type::Optional(_)) {
            self.error(
                format!(
                    "cannot index optional `{}` directly; handle `none` with `else` first",
                    obj.ty
                ),
                span,
            );
            return ExprInfo::error();
        }

        let (cur_ty, place) = self.auto_deref_place(&obj);
        let lock_count = place
            .as_ref()
            .map(|p| self.push_two_phase_read_locks(p, span))
            .unwrap_or(0);

        let result = match cur_ty {
            Type::List(elem_ty) => {
                let idx = self.check_expr(index, Some(&Type::Int(IntType::Usize)));
                self.reject_unhandled_fallible(&idx.ty, index.span);
                if !idx.ty.is_error() && !idx.ty.is_int() {
                    self.error(
                        format!("list index must be an integer, found `{}`", idx.ty),
                        index.span,
                    );
                }
                let elem_place = match place {
                    Some(mut p) => {
                        p.kind = PlaceKind::ThroughIndex;
                        Some(p)
                    }
                    None => Some(PlaceInfo {
                        root: None,
                        kind: PlaceKind::ThroughIndex,
                        mutable: false,
                        through_immutable_ref: false,
                        place_depth: self.block_depth + 1,
                        write_depth: usize::MAX,
                        mut_targets: Vec::new(),
                        key_borrows: Vec::new(),
                    }),
                };
                ExprInfo {
                    ty: *elem_ty,
                    value_depth: obj.value_depth,
                    write_depth: obj.write_depth,
                    borrowed_vars: obj.borrowed_vars,
                    place: elem_place,
                    ..ExprInfo::error()
                }
            }
            Type::Array(elem_ty, len) => {
                let idx = self.check_expr(index, Some(&Type::Int(IntType::Usize)));
                self.reject_unhandled_fallible(&idx.ty, index.span);
                if !idx.ty.is_error() && !idx.ty.is_int() {
                    self.error(
                        format!("array index must be an integer, found `{}`", idx.ty),
                        index.span,
                    );
                } else if !idx.ty.is_error() {
                    match &index.kind {
                        ExprKind::Literal(Literal::Int { value, .. }) if *value >= len as u128 => {
                            self.error(
                                format!(
                                    "array index {value} is out of bounds for fixed array of length {len}"
                                ),
                                index.span,
                            );
                        }
                        ExprKind::Unary {
                            op: UnaryOp::Neg,
                            expr: inner,
                        } => {
                            if let ExprKind::Literal(Literal::Int { value, .. }) = &inner.kind
                                && (*value > 0 || len == 0)
                            {
                                self.error(
                                    format!(
                                        "negative array index -{value} is out of bounds for fixed array of length {len}"
                                    ),
                                    index.span,
                                );
                            }
                        }
                        _ => {}
                    }
                }
                let elem_place = match place {
                    Some(mut p) => {
                        p.kind = PlaceKind::ThroughArrayIndex;
                        Some(p)
                    }
                    None => Some(PlaceInfo {
                        root: None,
                        kind: PlaceKind::ThroughArrayIndex,
                        mutable: false,
                        through_immutable_ref: false,
                        place_depth: self.block_depth + 1,
                        write_depth: usize::MAX,
                        mut_targets: Vec::new(),
                        key_borrows: Vec::new(),
                    }),
                };
                ExprInfo {
                    ty: *elem_ty,
                    value_depth: obj.value_depth,
                    write_depth: obj.write_depth,
                    borrowed_vars: obj.borrowed_vars,
                    place: elem_place,
                    ..ExprInfo::error()
                }
            }
            Type::Map(k_ty, v_ty) => {
                let key_borrows = self.check_map_lookup_key(&k_ty, index, index.span);
                let elem_place = match place {
                    Some(mut p) => {
                        p.kind = PlaceKind::ThroughIndex;
                        p.key_borrows.extend(key_borrows);
                        Some(p)
                    }
                    None => Some(PlaceInfo {
                        root: None,
                        kind: PlaceKind::ThroughIndex,
                        mutable: false,
                        through_immutable_ref: false,
                        place_depth: self.block_depth + 1,
                        write_depth: usize::MAX,
                        mut_targets: Vec::new(),
                        key_borrows,
                    }),
                };
                ExprInfo {
                    ty: *v_ty,
                    value_depth: obj.value_depth,
                    write_depth: obj.write_depth,
                    borrowed_vars: obj.borrowed_vars,
                    place: elem_place,
                    ..ExprInfo::error()
                }
            }
            Type::Str | Type::StrView => {
                let idx = self.check_expr(index, None);
                self.reject_unhandled_fallible(&idx.ty, index.span);
                match idx.ty {
                    Type::Range(_) => {
                        let (depth, borrows) = self.receiver_borrow_info(&obj, span);
                        ExprInfo {
                            ty: Type::StrView,
                            value_depth: depth,
                            borrowed_vars: borrows,
                            ..ExprInfo::error()
                        }
                    }
                    Type::Error => ExprInfo::error(),
                    other => {
                        self.error(
                            format!(
                                "string slicing requires a range like `0..5`, found `{other}`"
                            ),
                            index.span,
                        );
                        ExprInfo::error()
                    }
                }
            }
            other => {
                self.error(format!("cannot index value of type `{other}`"), span);
                ExprInfo::error()
            }
        };

        self.pop_locks(lock_count);
        result
    }

    fn check_try_expr(&mut self, inner: &'a Expr, span: Span) -> ExprInfo {
        let info = self.check_expr(inner, None);
        if info.ty.is_error() {
            return ExprInfo::error();
        }
        let Type::Fallible { ok, err } = info.ty else {
            self.error(
                format!(
                    "`try` can only be applied to a `fails` call, found `{}`",
                    info.ty
                ),
                span,
            );
            return ExprInfo::error();
        };
        let Some(fn_err) = self.error_type.clone() else {
            self.error(
                format!(
                    "`try` used in function `{}` which does not declare `fails`",
                    self.fn_name
                ),
                span,
            );
            return ExprInfo::error();
        };
        if !err.is_error() && !fn_err.is_error() && *err != fn_err {
            self.error(
                format!("`try` error type `{err}` does not match function's `fails {fn_err}`"),
                span,
            );
        }
        if info.err_depth > 0 {
            self.error(
                "cannot propagate error via `try`: the error may borrow a local variable (handle it with `else err { ... }` instead)",
                span,
            );
        }
        self.check_result_sources(true, &info.err_borrows, span);
        ExprInfo {
            ty: *ok,
            value_depth: info.value_depth,
            write_depth: info.write_depth,
            borrowed_vars: info.borrowed_vars,
            ..ExprInfo::error()
        }
    }

    fn check_else_value(
        &mut self,
        inner: &'a Expr,
        fallback: &'a Expr,
        expected: Option<&Type>,
        span: Span,
    ) -> ExprInfo {
        let (unwrapped, _, unwrap_ok) = self.unwrap_else_scrutinee_with_err(inner, false, span);
        if !unwrap_ok {
            let _ = self.check_expr(fallback, expected);
            return ExprInfo::error();
        }

        let fb_expected = if !unwrapped.ty.is_error() {
            Some(&unwrapped.ty)
        } else {
            expected
        };
        let mut fb = self.check_expr(fallback, fb_expected);
        self.reject_unhandled_fallible(&fb.ty, fallback.span);
        self.check_assignable_type(&unwrapped.ty, &mut fb, fallback.span);
        self.consume_value(&fb, fallback.span);

        self.merge_branch_expr_infos(unwrapped, fb, span)
    }

    fn check_else_block(
        &mut self,
        inner: &'a Expr,
        binding: Option<&Ident>,
        block: &'a Block,
        span: Span,
    ) -> ExprInfo {
        let has_binding = binding.is_some();
        let (unwrapped, err_meta, ok) =
            self.unwrap_else_scrutinee_with_err(inner, has_binding, span);
        if !ok {
            let _ = self.check_block(block, None, false);
            return ExprInfo::error();
        }

        let snap = self.snapshot_vars();
        self.push_scope();
        if let (Some(b), Some(em)) = (binding, err_meta) {
            self.define_var(
                b.name.clone(),
                em.ty,
                false,
                em.depth,
                self.block_depth,
                em.borrows,
            );
        }
        let mut diverges = false;
        for (i, s) in block.stmts.iter().enumerate() {
            self.remaining_scopes.push(RemainingScope {
                block_depth: self.block_depth,
                remaining: &block.stmts[i..],
                loop_depth: None,
                loop_stmts: None,
                loop_cond: None,
            });
            if self.check_stmt(s) {
                diverges = true;
            }
            self.remaining_scopes.pop();
        }
        self.pop_scope();
        self.restore_vars(snap);

        if !diverges {
            self.error(
                "`else` handler block must exit via `return`, `fail`, `break`, or `continue`",
                block.span,
            );
        }

        unwrapped
    }

    fn unwrap_else_scrutinee_with_err(
        &mut self,
        inner: &'a Expr,
        has_err_binding: bool,
        span: Span,
    ) -> (ExprInfo, Option<ErrMeta>, bool) {
        // Special form: `&mut n1.next else { ... }` borrows `&mut Node` when `n1.next: Node?` (or `&mut Node?`).
        if let ExprKind::Unary {
            op: UnaryOp::RefMut,
            expr: place_expr,
        } = &inner.kind
        {
            let pinfo = self.check_expr(place_expr, None);
            if let Type::Optional(opt_inner) = &pinfo.ty {
                if has_err_binding {
                    self.error("optional `else` handler cannot bind an error variable", span);
                }
                let mut depth = pinfo.value_depth;
                let mut wdepth = pinfo.write_depth;
                let mut borrows = pinfo.borrowed_vars.clone();
                if let Some(p) = &pinfo.place {
                    if !p.mutable {
                        self.error(
                            "cannot mutably borrow through an immutable place",
                            inner.span,
                        );
                    }
                    if let Some(r) = p.root {
                        self.check_not_locked(r, true, "mutably borrow", inner.span);
                        borrows.push(BorrowEntry {
                            target: r,
                            mutable: true,
                            span: inner.span,
                        });
                    }
                    depth = depth.max(p.place_depth);
                    wdepth = wdepth.min(p.write_depth);
                } else {
                    self.error("cannot take `&mut` of a temporary optional value", inner.span);
                }
                let out_ty = match opt_inner.as_ref() {
                    Type::Ref {
                        mutable: true,
                        inner: target,
                    } => Type::Ref {
                        mutable: true,
                        inner: target.clone(),
                    },
                    other => Type::Ref {
                        mutable: true,
                        inner: Box::new(other.clone()),
                    },
                };
                return (
                    ExprInfo {
                        ty: out_ty,
                        value_depth: depth,
                        write_depth: wdepth,
                        borrowed_vars: borrows,
                        ..ExprInfo::error()
                    },
                    None,
                    true,
                );
            }
        }

        let info = self.check_expr(inner, None);
        if info.ty.is_error() {
            return (ExprInfo::error(), None, false);
        }

        match info.ty.clone() {
            Type::Fallible { ok, err } => {
                if !has_err_binding && matches!(ok.as_ref(), Type::Optional(_)) {
                    self.error(
                        format!(
                            "ambiguous `else` on `{ok} fails {err}`: handle the error first with `try` or `else err {{ ... }}`"
                        ),
                        span,
                    );
                    return (ExprInfo::error(), None, false);
                }
                let em = ErrMeta {
                    ty: *err,
                    depth: info.err_depth,
                    borrows: info.err_borrows,
                };
                (
                    ExprInfo {
                        ty: *ok,
                        value_depth: info.value_depth,
                        write_depth: info.write_depth,
                        borrowed_vars: info.borrowed_vars,
                        ..ExprInfo::error()
                    },
                    Some(em),
                    true,
                )
            }
            Type::Optional(opt_inner) => {
                if has_err_binding {
                    self.error(
                        "optional `else` handler cannot bind an error variable (use `else { ... }` without a name)",
                        span,
                    );
                }
                if let Some(place) = &info.place
                    && place.kind != PlaceKind::DirectVar
                    && !self.registry.is_auto_copy(&opt_inner)
                {
                    if let Some(r) = place.root {
                        self.check_not_locked(r, false, "borrow", inner.span);
                    }
                    let depth = info.value_depth.max(place.place_depth);
                    let mut borrows = info.borrowed_vars;
                    if let Some(r) = place.root {
                        borrows.push(BorrowEntry {
                            target: r,
                            mutable: false,
                            span: inner.span,
                        });
                    }
                    let borrowed_ty = match opt_inner.as_ref() {
                        Type::Ref { inner: target, .. } => Type::make_ref(false, (**target).clone()),
                        other => Type::make_ref(false, other.clone()),
                    };
                    return (
                        ExprInfo {
                            ty: borrowed_ty,
                            value_depth: depth,
                            borrowed_vars: borrows,
                            ..ExprInfo::error()
                        },
                        None,
                        true,
                    );
                }

                self.consume_value(&info, inner.span);
                (
                    ExprInfo {
                        ty: *opt_inner,
                        value_depth: info.value_depth,
                        write_depth: info.write_depth,
                        borrowed_vars: info.borrowed_vars,
                        ..ExprInfo::error()
                    },
                    None,
                    true,
                )
            }
            other => {
                self.error(
                    format!(
                        "`else` requires an optional (`T?`) or fallible (`fails`) expression, found `{other}`"
                    ),
                    span,
                );
                (ExprInfo::error(), None, false)
            }
        }
    }

    // -------------------------------------------------------------------------
    // Type compatibility, coercions, and branch state merging
    // -------------------------------------------------------------------------

    fn reject_unhandled_fallible(&mut self, ty: &Type, span: Span) {
        if let Type::Fallible { ok, err } = ty {
            self.error(
                format!(
                    "unhandled error on `{ok} fails {err}`: handle it with `else` or propagate with `try`"
                ),
                span,
            );
        }
    }

    fn finalize_inferred_type(&mut self, ty: &Type, span: Span) -> Type {
        match ty {
            Type::List(inner) if **inner == Type::Unknown => {
                self.error(
                    "cannot infer element type of empty list `[]`; add a type annotation",
                    span,
                );
                Type::Error
            }
            Type::Map(k, v) if **k == Type::Unknown || **v == Type::Unknown => {
                self.error(
                    "cannot infer key/value types of empty map `[:]`; add a type annotation",
                    span,
                );
                Type::Error
            }
            Type::Optional(inner) if **inner == Type::Unknown => {
                self.error(
                    "cannot infer type of `none`; add a type annotation like `let x: int? = none`",
                    span,
                );
                Type::Error
            }
            Type::Array(inner, len) => {
                let fin = self.finalize_inferred_type(inner, span);
                if fin.is_error() {
                    Type::Error
                } else {
                    Type::Array(Box::new(fin), *len)
                }
            }
            other => other.clone(),
        }
    }

    fn check_assignable_type(
        &mut self,
        expected: &Type,
        actual: &mut ExprInfo,
        span: Span,
    ) -> Type {
        if expected.is_error() || actual.ty.is_error() || actual.ty.is_never() {
            return expected.clone();
        }
        if expected == &actual.ty {
            return expected.clone();
        }

        match (expected, &actual.ty) {
            (Type::List(_), Type::List(a)) if **a == Type::Unknown => return expected.clone(),
            (Type::Map(_, _), Type::Map(ak, av))
                if **ak == Type::Unknown && **av == Type::Unknown =>
            {
                return expected.clone();
            }
            (Type::Optional(_), Type::Optional(a)) if **a == Type::Unknown => {
                return expected.clone();
            }
            (Type::Optional(exp_inner), act) if exp_inner.as_ref() == act => {
                return expected.clone();
            }
            (
                Type::Ref {
                    mutable: false,
                    inner: exp_in,
                },
                Type::Ref {
                    mutable: true,
                    inner: act_in,
                },
            ) if exp_in == act_in => {
                return expected.clone();
            }
            (
                Type::Optional(opt_in),
                Type::Ref {
                    mutable: true,
                    inner: act_in,
                },
            ) if matches!(
                opt_in.as_ref(),
                Type::Ref { mutable: false, inner } if inner == act_in
            ) =>
            {
                return expected.clone();
            }
            (Type::StrView, Type::Ref { inner, .. }) if **inner == Type::Str => {
                return Type::StrView;
            }
            _ => {}
        }

        if let (
            Type::Ref {
                mutable: exp_mut,
                inner: exp_in,
            },
            Type::Ref {
                inner: act_in, ..
            },
        ) = (expected, &actual.ty)
            && let (Type::List(el), Type::Array(ae, len)) = (exp_in.as_ref(), act_in.as_ref())
            && el == ae
        {
            let prefix = if *exp_mut { "&mut " } else { "&" };
            self.error(
                format!(
                    "type mismatch: expected `{expected}`, found `{}` (`{expected}` points to a dynamic list, not a fixed array; use `{prefix}[{ae}; {len}]` as the parameter type)",
                    actual.ty
                ),
                span,
            );
            return Type::Error;
        }

        self.error(
            format!("type mismatch: expected `{expected}`, found `{}`", actual.ty),
            span,
        );
        Type::Error
    }

    fn merge_branch_expr_infos(&mut self, a: ExprInfo, b: ExprInfo, span: Span) -> ExprInfo {
        if a.diverges {
            return b;
        }
        if b.diverges {
            return a;
        }
        if a.ty.is_error() || b.ty.is_error() {
            return ExprInfo::error();
        }

        let ty = if a.ty == b.ty {
            a.ty.clone()
        } else if let Type::Optional(inner) = &a.ty
            && (**inner == Type::Unknown || **inner == b.ty)
        {
            if **inner == Type::Unknown {
                Type::Optional(Box::new(b.ty.clone()))
            } else {
                a.ty.clone()
            }
        } else if let Type::Optional(inner) = &b.ty
            && (**inner == Type::Unknown || **inner == a.ty)
        {
            if **inner == Type::Unknown {
                Type::Optional(Box::new(a.ty.clone()))
            } else {
                b.ty.clone()
            }
        } else {
            self.error(
                format!("branch types do not match: `{}` vs `{}`", a.ty, b.ty),
                span,
            );
            return ExprInfo::error();
        };

        let mut borrows = a.borrowed_vars;
        borrows.extend(b.borrowed_vars);
        ExprInfo {
            ty,
            value_depth: a.value_depth.max(b.value_depth),
            write_depth: a.write_depth.min(b.write_depth),
            err_depth: a.err_depth.max(b.err_depth),
            err_borrows: [a.err_borrows, b.err_borrows].concat(),
            borrowed_vars: borrows,
            place: None,
            diverges: false,
            beyond_depth: None,
        }
    }

    fn snapshot_vars(&self) -> Vec<VarInfo> {
        self.vars.clone()
    }

    /// Restores variable state to `snap`, safely truncating dead inner-scope vars
    /// and stripping any invalid borrow entries that pointed past `snap.len()`.
    fn restore_vars(&mut self, snap: Vec<VarInfo>) {
        let n = snap.len();
        self.vars.truncate(n);
        for (dst, src) in self.vars.iter_mut().zip(snap) {
            *dst = src;
        }
        for v in &mut self.vars {
            v.holds_borrows.retain(|b| b.target < n);
        }
    }

    fn merge_two_branches(
        &mut self,
        after_then: Vec<VarInfo>,
        then_div: bool,
        after_else: Vec<VarInfo>,
        else_div: bool,
    ) {
        if then_div && !else_div {
            self.restore_vars(after_else);
            return;
        }
        if else_div && !then_div {
            self.restore_vars(after_then);
            return;
        }
        if then_div && else_div {
            return;
        }
        let cur_len = self.vars.len();
        let base_len = cur_len.min(after_then.len()).min(after_else.len());
        for i in 0..base_len {
            let t = &after_then[i];
            let e = &after_else[i];
            self.vars[i].move_state = merge_move_states(t.move_state, e.move_state);
            self.vars[i].value_depth = t.value_depth.max(e.value_depth);
            self.vars[i].write_depth = t.write_depth.min(e.write_depth);
            let mut borrows = t.holds_borrows.clone();
            borrows.extend(e.holds_borrows.iter().copied());
            borrows.retain(|b| b.target < cur_len);
            borrows.sort_by_key(|b| (b.target, b.mutable));
            borrows.dedup_by_key(|b| (b.target, b.mutable));
            self.vars[i].holds_borrows = borrows;
        }
    }

    fn merge_many_branches(&mut self, snap: Vec<VarInfo>, states: Vec<(Vec<VarInfo>, bool)>) {
        let live: Vec<&Vec<VarInfo>> = states
            .iter()
            .filter(|(_, div)| !*div)
            .map(|(s, _)| s)
            .collect();
        if live.is_empty() {
            return;
        }
        let base_len = snap.len();
        self.restore_vars(snap);
        for i in 0..base_len {
            let mut state = live[0][i].move_state;
            let mut depth = live[0][i].value_depth;
            let mut wdepth = live[0][i].write_depth;
            let mut borrows = live[0][i].holds_borrows.clone();
            for other in &live[1..] {
                state = merge_move_states(state, other[i].move_state);
                depth = depth.max(other[i].value_depth);
                wdepth = wdepth.min(other[i].write_depth);
                borrows.extend(other[i].holds_borrows.iter().copied());
            }
            borrows.retain(|b| b.target < base_len);
            borrows.sort_by_key(|b| (b.target, b.mutable));
            borrows.dedup_by_key(|b| (b.target, b.mutable));
            self.vars[i].move_state = state;
            self.vars[i].value_depth = depth;
            self.vars[i].write_depth = wdepth;
            self.vars[i].holds_borrows = borrows;
        }
    }
}

/// What a call's result (or error) borrows from its arguments.
struct ResultBorrows {
    depth: usize,
    write_depth: usize,
    borrows: Vec<BorrowEntry>,
}

impl Default for ResultBorrows {
    fn default() -> Self {
        Self {
            depth: 0,
            write_depth: usize::MAX,
            borrows: Vec::new(),
        }
    }
}

struct ErrMeta {
    ty: Type,
    depth: usize,
    borrows: Vec<BorrowEntry>,
}

trait TypeRefExt {
    fn is_ref_like(&self) -> bool;
}

impl TypeRefExt for Type {
    fn is_ref_like(&self) -> bool {
        matches!(self, Type::Ref { .. })
    }
}

fn merge_into_var_state(dst: &mut [VarInfo], src: &[VarInfo]) {
    let n = dst.len().min(src.len());
    for i in 0..n {
        dst[i].move_state = merge_move_states(dst[i].move_state, src[i].move_state);
        dst[i].value_depth = dst[i].value_depth.max(src[i].value_depth);
        dst[i].write_depth = dst[i].write_depth.min(src[i].write_depth);
        for b in &src[i].holds_borrows {
            if !dst[i]
                .holds_borrows
                .iter()
                .any(|x| x.target == b.target && x.mutable == b.mutable)
            {
                dst[i].holds_borrows.push(*b);
            }
        }
    }
}

fn var_states_equiv(a: &[VarInfo], b: &[VarInfo]) -> bool {
    let n = a.len().min(b.len());
    for i in 0..n {
        if a[i].move_state != b[i].move_state
            || a[i].value_depth != b[i].value_depth
            || a[i].write_depth != b[i].write_depth
            || a[i].holds_borrows.len() != b[i].holds_borrows.len()
        {
            return false;
        }
        for x in &b[i].holds_borrows {
            if !a[i]
                .holds_borrows
                .iter()
                .any(|y| y.target == x.target && y.mutable == x.mutable)
            {
                return false;
            }
        }
    }
    true
}

fn is_untyped_numeric_literal(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::Literal(Literal::Int { suffix: None, .. } | Literal::Float { suffix: None, .. }) => {
            true
        }
        ExprKind::Unary {
            op: UnaryOp::Neg,
            expr: inner,
        } => is_untyped_numeric_literal(inner),
        _ => false,
    }
}

fn merge_move_states(a: MoveState, b: MoveState) -> MoveState {
    match (a, b) {
        (MoveState::Available, MoveState::Available) => MoveState::Available,
        (MoveState::Moved(s), MoveState::Moved(_)) => MoveState::Moved(s),
        (MoveState::Moved(s) | MoveState::ConditionallyMoved(s), _)
        | (_, MoveState::Moved(s) | MoveState::ConditionallyMoved(s)) => {
            MoveState::ConditionallyMoved(s)
        }
    }
}

// =============================================================================
// AST reference scan for NLL last-use borrow unlocking (respecting shadowing)
// =============================================================================

fn stmts_reference_name(stmts: &[Stmt], name: &str) -> bool {
    for stmt in stmts {
        match &stmt.kind {
            StmtKind::Let {
                name: binding,
                value,
                ..
            } => {
                if expr_references_name(value, name) {
                    return true;
                }
                if binding.name == name {
                    return false;
                }
            }
            StmtKind::Assign { target, value, .. } => {
                if expr_references_name(target, name) || expr_references_name(value, name) {
                    return true;
                }
            }
            StmtKind::Return(Some(e)) | StmtKind::Fail(e) | StmtKind::Expr { expr: e, .. } => {
                if expr_references_name(e, name) {
                    return true;
                }
            }
            StmtKind::Return(None) | StmtKind::Break | StmtKind::Continue => {}
            StmtKind::While { cond, body } => {
                if expr_references_name(cond, name) || stmts_reference_name(&body.stmts, name) {
                    return true;
                }
            }
            StmtKind::For {
                binding,
                iter,
                body,
            } => {
                if expr_references_name(iter, name) {
                    return true;
                }
                if binding.name != name && stmts_reference_name(&body.stmts, name) {
                    return true;
                }
            }
        }
    }
    false
}

fn expr_references_name(expr: &Expr, name: &str) -> bool {
    match &expr.kind {
        ExprKind::Ident(s) => s == name,
        ExprKind::Literal(_) => false,
        ExprKind::List(xs) => xs.iter().any(|x| expr_references_name(x, name)),
        ExprKind::ArrayRepeat { value, .. } => expr_references_name(value, name),
        ExprKind::Map(entries) => entries
            .iter()
            .any(|(k, v)| expr_references_name(k, name) || expr_references_name(v, name)),
        ExprKind::Unary { expr, .. }
        | ExprKind::Cast { expr, .. }
        | ExprKind::Field { object: expr, .. }
        | ExprKind::Try(expr) => expr_references_name(expr, name),
        ExprKind::Binary { left, right, .. }
        | ExprKind::Range {
            start: left,
            end: right,
        }
        | ExprKind::Index {
            object: left,
            index: right,
        }
        | ExprKind::ElseValue {
            expr: left,
            fallback: right,
        } => expr_references_name(left, name) || expr_references_name(right, name),
        ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } => {
            expr_references_name(cond, name)
                || expr_references_name(then_expr, name)
                || expr_references_name(else_expr, name)
        }
        ExprKind::If {
            cond,
            then_branch,
            else_branch,
        } => {
            if expr_references_name(cond, name) || stmts_reference_name(&then_branch.stmts, name) {
                return true;
            }
            match else_branch.as_deref() {
                Some(ElseBranch::Block(b)) => stmts_reference_name(&b.stmts, name),
                Some(ElseBranch::If(e)) => expr_references_name(e, name),
                None => false,
            }
        }
        ExprKind::When { scrutinee, arms } => {
            if expr_references_name(scrutinee, name) {
                return true;
            }
            arms.iter().any(|arm| {
                let shadowed = match &arm.pattern {
                    Pattern::Variant { bindings, .. } => bindings.iter().any(|b| b.name == name),
                    _ => false,
                };
                !shadowed && stmts_reference_name(&arm.body.stmts, name)
            })
        }
        ExprKind::Call { callee, args } => {
            expr_references_name(callee, name)
                || args.iter().any(|a| expr_references_name(&a.value, name))
        }
        ExprKind::ElseBlock {
            expr,
            binding,
            block,
        } => {
            if expr_references_name(expr, name) {
                return true;
            }
            let shadowed = binding.as_ref().is_some_and(|b| b.name == name);
            !shadowed && stmts_reference_name(&block.stmts, name)
        }
        ExprKind::Block(b) => stmts_reference_name(&b.stmts, name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser};

    fn check_ok(src: &str) -> TypeRegistry {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
        let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
        check(&prog).unwrap_or_else(|e| panic!("expected check ok, got errors: {e:?}"))
    }

    fn check_err(src: &str, needle: &str) {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("lex failed: {e:?}"));
        let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("parse failed: {e:?}"));
        let errs = check(&prog).expect_err(&format!("expected check error containing `{needle}`"));
        assert!(
            errs.iter().any(|d| d.message.contains(needle)),
            "expected error containing `{needle}`, got:\n{errs:?}"
        );
    }

    fn check_any_err(src: &str, label: &str) {
        let tokens = lexer::lex(src).unwrap_or_else(|e| panic!("{label}: lex failed: {e:?}"));
        let prog = parser::parse(&tokens).unwrap_or_else(|e| panic!("{label}: parse failed: {e:?}"));
        assert!(
            check(&prog).is_err(),
            "{label}: expected check error, but program passed!"
        );
    }

    // -------------------------------------------------------------------------
    // Positive tests
    // -------------------------------------------------------------------------

    #[test]
    fn showcase_checks_cleanly() {
        let src = include_str!("../examples/showcase.kr");
        let reg = check_ok(src);
        assert_eq!(reg.structs.len(), 3);
        assert_eq!(reg.enums.len(), 1);
        assert_eq!(reg.functions.len(), 6);
    }

    #[test]
    fn sized_primitives_constants_ranges_and_casts() {
        check_ok(
            r#"
fn main() {
    let a: i8 = -128
    let b: i8 = 127
    let c: u8 = 255
    let d: u8 = 1 + c
    let e: i64 = -9223372036854775808
    let f: f32 = 1.5
    let g: f64 = -float.inf
    let ch: char = c as char
    let ok = g.is_inf() && !f.is_nan() && (a as i32) < (b as i32)
    let m = u8.max
    let n = i128.min
    let mut xs: [int] = [1, 2, 3]
    for i in 0..xs.len() {
        print(xs[i], d, e, ok, m, n, ch)
    }
}
"#,
        );
    }

    #[test]
    fn if_and_when_expressions_infer_value_types() {
        check_ok(
            r#"
enum Mode { Fast, Slow }

fn pick(flag: bool, m: &Mode) -> int {
    let n = if flag { 10 } else { 20 }
    let extra = when m {
        Mode.Fast { 1 }
        Mode.Slow { 2 }
    }
    return n + extra
}
"#,
        );
    }

    #[test]
    fn nll_unlocks_after_last_use_and_allows_reinit_after_move() {
        check_ok(
            r#"
struct User { name: str, age: int }

fn store(u: User) { print(&u.name) }

fn main() {
    let mut users = [User(name: str("Alice"), age: 25)]
    let u: &mut User = &mut users[0]
    u.age += 1
    print(u.age)
    users.push(User(name: str("Bob"), age: 30))

    let mut alice = User(name: str("Alice"), age: 25)
    store(alice)
    alice = User(name: str("New"), age: 1)
    print(&alice.name)
}
"#,
        );
    }

    #[test]
    fn add_copy_and_outer_counter_mutation() {
        check_ok(
            r#"
struct Shape { r: f64 }

fn describe(s: &Shape) -> &str {
    return "circle"
}

fn add_copy(names: &mut [str], name: &str) {
    names.push(name.copy())
}

fn main() {
    let mut shape = Shape(r: 3.0)
    let label = describe(&shape)
    shape.r = 5.0
    print(label, shape.r)

    let mut names: [str] = []
    let mut count = 0
    {
        let text = str("Eve")
        add_copy(&mut names, &text)
        count += 1
    }
    print(&names[0], count)
}
"#,
        );
    }

    #[test]
    fn recursive_node_optional_borrow_mut_borrow_and_take() {
        check_ok(
            r#"
struct Node {
    value: int
    next: Node?
}

fn main() {
    let n2 = Node(value: 2, next: none)
    let mut n1 = Node(value: 1, next: n2)
    let second = n1.next else { return }
    print(second.value)

    let m = &mut n1.next else { return }
    m.value = 20
    print(m.value)

    let mut detached = n1.next.take() else { return }
    detached.value = 30
    let view: &Node = &n1
    let other: &Node = view
    print(view.value, other.value, detached.value)
}
"#,
        );
    }

    #[test]
    fn optional_plus_fails_unwrapped_in_order() {
        check_ok(
            r#"
struct User { age: int }

fn find_user(id: int) -> User? fails &str {
    if id < 0 { fail "bad id" }
    return User(age: 20)
}

fn load(id: int) -> User fails &str {
    let maybe = try find_user(id)
    return maybe else User(age: 0)
}

fn main() {
    let u = load(1) else err {
        print(err)
        return
    }
    print(u.age)
}
"#,
        );
    }

    #[test]
    fn diverging_if_branch_keeps_variable_available() {
        check_ok(
            r#"
struct User { name: str }
fn store(u: User) { print(&u.name) }

fn demo(flag: bool) {
    let alice = User(name: str("Alice"))
    if flag {
        store(alice)
        return
    }
    print(&alice.name)
}
"#,
        );
    }

    #[test]
    fn supports_optional_if_branches_and_for_mut_loop() {
        check_ok(
            r#"
struct User { age: int }

fn pick(a: bool, b: bool) -> int? {
    let x = if a { 1 } else if b { none } else { 2 }
    return x
}

fn bump_all(users: &mut [User]) {
    for u in users {
        u.age += 1
    }
}
"#,
        );
    }

    #[test]
    fn valid_idioms_views_reborrows_two_phase_and_block_values() {
        // ok01: chained trim + slice on `&str` param
        check_ok("fn f(s: &str) -> &str { return s.trim().slice(0, 3) else \"\" }\n");

        // ok02: `parse_users` returning views into `text`
        check_ok(
            r#"
struct UserView { name: &str, age: int }
fn parse_users(text: &str) -> [UserView] {
    let mut users: [UserView] = []
    for line in text.lines() {
        let name = line.slice(0, 5) else line
        users.push(UserView(name: name, age: 20))
    }
    return users
}
"#,
        );

        // ok03 & ok04: shrinking `&str` view repeatedly and in a loop
        check_ok(
            r#"
fn shrink(s: &str) -> &str {
    let mut v = s
    v = v.trim()
    v = v.trim()
    let mut i = 0
    while i < 3 {
        v = v.trim()
        i += 1
    }
    return v
}
"#,
        );

        // ok05: returning field borrow through a local copy of a `&User` param
        check_ok(
            r#"
struct User { name: str }
fn get_name(u: &User) -> &str {
    let r = u
    return &r.name
}
"#,
        );

        // ok06 & ok07: two-phase `xs.push(xs.len() as int)` and `xs.push(xs[0])`
        check_ok(
            r#"
fn demo() {
    let mut xs = [1, 2, 3]
    xs.push(xs.len() as int)
    xs.push(xs[0])
}
"#,
        );

        // ok08 & ok09: reusing `&mut User` across calls (`show(u)` then `edit(u)`, `edit(u)` twice)
        check_ok(
            r#"
struct User { age: int }
fn show(u: &User) { print(u.age) }
fn edit(u: &mut User) { u.age += 1 }
fn demo() {
    let mut users = [User(age: 10)]
    let u = &mut users[0]
    show(u)
    edit(u)
    edit(u)
}
"#,
        );

        // ok10, ok11, ok12: `&str` canonicalization across `for`, `when`, and ternary
        check_ok(
            r#"
enum Msg { Text(body: str), Empty }
fn demo(xs: &[str], m: &Msg, flag: bool) {
    for s in xs {
        if s == "hi" {
            let pick = flag ? s : "other"
            print(pick)
        }
    }
    when m {
        Text(body) {
            if body == "hello" { print(body) }
        }
        Empty {}
    }
}
"#,
        );

        // ok13: list declared inside an inner block holding inner-block local refs
        check_ok(
            r#"
fn ok(cond: bool) {
    if cond {
        let y = 10
        let mut xs: [&int] = []
        xs.push(&y)
        print(*xs[0])
    }
}
"#,
        );

        // ok16 & ok17: moving local bindings out of `when` / `if` expression arms (must never panic!)
        check_ok(
            r#"
enum Msg { Text(s: str), Empty }
fn pick(m: Msg, flag: bool) -> str {
    let a = when m {
        Text(s) { s }
        Empty { str("empty") }
    }
    let b = if flag {
        let tmp = str("yes")
        tmp
    } else {
        a
    }
    return b
}
"#,
        );
    }

    // -------------------------------------------------------------------------
    // Negative safety tests (every rule in DESIGN.md, PLAN.md, and soundness audits)
    // -------------------------------------------------------------------------

    #[test]
    fn rejects_numeric_overflow_and_implicit_mixing() {
        check_err("fn f() { let x: u8 = 256 }", "does not fit in `u8`");
        check_err("fn f() { let x: i8 = -129 }", "does not fit in `i8`");
        check_err("fn f() { let x: u8 = -1 }", "cannot negate unsigned");
        check_err(
            "fn f(a: u8, b: i32) { let c = a + b }",
            "cannot apply `+` to `u8` and `i32`",
        );
        check_err(
            "fn f(a: int, b: float) { let c = a + b }",
            "cannot apply `+` to `i64` and `f64`",
        );
    }

    #[test]
    fn rejects_recursive_infinite_size_struct_deterministically() {
        check_err("struct Bad { next: Bad }", "infinite size");
        let src = "struct A { b: B }\nstruct B { a: A }\n";
        let tokens = lexer::lex(src).unwrap();
        let prog = parser::parse(&tokens).unwrap();
        let first = check(&prog).unwrap_err();
        for _ in 0..8 {
            let again = check(&prog).unwrap_err();
            assert_eq!(first, again, "cycle errors must be deterministic");
        }
    }

    #[test]
    fn rejects_invalid_top_level_decls_void_mapkey_and_main_sig() {
        check_err("fn bad(x: void) {}", "`void` cannot be used as a value type");
        check_err(
            "struct S { m: [float: int] }",
            "cannot be used as a map key",
        );
        check_err("fn main(x: int) {}", "`main` cannot take parameters");
        check_err("fn main() -> int { return 0 }", "`main` must return `void`");
        check_err(
            "struct A { x: int }\nstruct A {}\nfn f() { let a = A(1) }\n",
            "duplicate type `A`",
        );
        check_err(
            "struct A { x: int }\nfn A() -> int { return 1 }\n",
            "conflicts with existing type `A`",
        );
        // Unknown type in signature reported once, not duplicated.
        let dup2_tokens = lexer::lex("fn f(s: &Nope) -> int { return 1 }\nfn main() {}\n").unwrap();
        let dup2_prog = parser::parse(&dup2_tokens).unwrap();
        let dup2_errs = check(&dup2_prog).unwrap_err();
        assert_eq!(dup2_errs.len(), 1, "expected single error, got: {dup2_errs:?}");
    }

    #[test]
    fn rejects_returning_borrow_of_local_or_owned_param() {
        check_err(
            "fn bad() -> &str { let s = str(\"hello\"); return &s }",
            "cannot return a value that borrows a local variable",
        );
        // bad01 & bad02: owned parameters are destroyed on return!
        check_err("fn bad(s: str) -> &str { return &s }", "borrows a local variable");
        check_err("fn bad(x: int) -> &int { return &x }", "borrows a local variable");
        // bad26 & bad27: local stack header / stack pointer escape!
        check_err(
            "fn bad() -> &[int] { let xs = [1, 2]; return &xs }",
            "borrows a local variable",
        );
        check_err(
            "struct W { p: &int }\nfn bad() -> W { let x = 1; return W(p: &x) }",
            "borrows a local variable",
        );
    }

    #[test]
    fn rejects_escaping_if_block_borrow_via_first_word() {
        check_err(
            r#"
fn first_word(s: &str) -> &str {
    return s[0..5]
}

fn bad(ready: bool) {
    let mut name: &str = ""
    if ready {
        let text = str("hello world")
        name = first_word(&text)
    }
    print(name)
}
"#,
            "shorter lifetime",
        );
    }

    #[test]
    fn rejects_returned_borrow_violated_by_push() {
        check_err(
            r#"
struct User { age: int }

fn oldest(users: &[User]) -> &User {
    return &users[0]
}

fn bad() {
    let mut users = [User(age: 20)]
    let u = oldest(&users)
    users.push(User(age: 30))
    print(u.age)
}
"#,
            "while it is borrowed",
        );
    }

    #[test]
    fn rejects_borrowing_if_scoped_string_through_helper() {
        check_err(
            r#"
struct UserView { name: &str }

fn parse_users(text: &str) -> [UserView] {
    let mut users: [UserView] = []
    users.push(UserView(name: text))
    return users
}

fn bad(ready: bool, raw: &str) {
    let mut users: [UserView] = []
    if ready {
        let text = raw.copy()
        users = parse_users(&text)
    }
    print(users[0].name)
}
"#,
            "shorter lifetime",
        );
    }

    #[test]
    fn rejects_moving_out_of_list_or_through_pointer() {
        check_err(
            r#"
struct User { name: str }
fn bad(users: &[User]) {
    let u = users[0]
    print(&u.name)
}
"#,
            "cannot move non-copy value",
        );
        check_err(
            r#"
struct User { name: str }
fn bad(p: &User) {
    let u = *p
    print(&u.name)
}
"#,
            "cannot move non-copy value",
        );
    }

    #[test]
    fn rejects_mut_borrow_through_immutable_ref_and_nested_refs() {
        check_err(
            r#"
struct Node { value: int }
fn bad(p: &Node) {
    let q = &mut p.value
    *q = 10
}
"#,
            "through an immutable `&` pointer",
        );
        check_err(
            r#"
struct Node { value: int }
fn bad(p: &&mut Node) {
    p.value = 10
}
"#,
            "immutable pointer",
        );
    }

    #[test]
    fn rejects_local_borrow_conflicts_including_same_statement() {
        check_err(
            r#"
struct User { age: int }
fn bad() {
    let mut users = [User(age: 1)]
    let u: &mut User = &mut users[0]
    users.push(User(age: 2))
    print(u.age)
}
"#,
            "while it is mutably borrowed",
        );
        check_err(
            r#"
struct User { age: int }
fn bad() {
    let mut users = [User(age: 1)]
    let u: &mut User = &mut users[0]
    users.push(u.copy())
}
"#,
            "while it is mutably borrowed",
        );
        check_err(
            r#"
fn bad() {
    let mut x = 1
    let p = &mut x
    let y = x
    *p = 2
    print(y, *p)
}
"#,
            "while it is mutably borrowed",
        );
    }

    #[test]
    fn rejects_call_site_aliasing_and_for_loop_mutation() {
        check_err(
            r#"
fn swap(a: &mut int, b: &mut int) {}
fn bad() {
    let mut x = 1
    swap(&mut x, &mut x)
}
"#,
            "cannot borrow `x` multiple times in the same call",
        );
        check_err(
            r#"
fn cmp(a: &mut int, b: &int) {}
fn bad() {
    let mut x = 1
    cmp(&mut x, &x)
}
"#,
            "cannot borrow `x` multiple times in the same call",
        );
        check_err(
            r#"
fn bad() {
    let mut xs = [1, 2, 3]
    for x in &xs {
        xs.push(4)
        print(x)
    }
}
"#,
            "while it is borrowed",
        );
    }

    #[test]
    fn rejects_use_after_move_conditional_move_and_loop_move() {
        check_err(
            r#"
struct User { name: str }
fn store(u: User) {}
fn bad() {
    let a = User(name: str("A"))
    store(a)
    print(&a.name)
}
"#,
            "use of moved value `a`",
        );
        check_err(
            r#"
struct User { name: str }
fn store(u: User) {}
fn bad(flag: bool) {
    let a = User(name: str("A"))
    if flag {
        store(a)
    }
    print(&a.name)
}
"#,
            "may have been moved in an earlier branch",
        );
        check_err(
            r#"
struct User { name: str }
fn store(u: User) {}
fn bad() {
    let a = User(name: str("A"))
    for i in 0..3 {
        store(a)
    }
}
"#,
            "may have been moved",
        );
    }

    #[test]
    fn rejects_copying_mut_ptr_and_mutating_after_freeze() {
        check_err(
            r#"
struct Node { v: int }
fn bad() {
    let mut node = Node(v: 1)
    let n = &mut node
    let c = n.copy()
    print(c.v)
}
"#,
            "exclusive `&mut` pointers cannot be copied",
        );
        check_err(
            r#"
struct Node { v: int }
fn bad() {
    let mut node = Node(v: 1)
    let n = &mut node
    let view: &Node = n
    n.v = 2
    print(view.v)
}
"#,
            "use of moved value `n`",
        );
    }

    #[test]
    fn rejects_optional_direct_access_ambiguous_else_and_non_exhaustive_when() {
        check_err(
            r#"
struct User { age: int }
fn bad(u: User?) {
    print(u.age)
}
"#,
            "handle `none` with `else` first",
        );
        check_err(
            r#"
struct User { age: int }
fn find() -> User? fails &str { return none }
fn bad() {
    let u = find() else User(age: 0)
    print(u.age)
}
"#,
            "ambiguous `else`",
        );
        check_err(
            r#"
enum Shape { Circle(r: f64), Rect(w: f64, h: f64) }
fn bad(s: &Shape) -> f64 {
    when s {
        Circle(r) { return r }
    }
}
"#,
            "missing variant(s): Rect",
        );
        check_err(
            r#"
fn f() -> int fails &str { return 1 }
fn bad() {
    let x = f()
    print(x)
}
"#,
            "unhandled error",
        );
    }

    #[test]
    fn rejects_missing_return_non_diverging_else_and_bad_break() {
        check_err(
            "fn bad(flag: bool) -> int {\n  if flag { return 1 }\n}\n",
            "must return a value of type `i64` on all paths",
        );
        check_err(
            "fn bad(x: int?) {\n  let y = x else { print(1) }\n  print(y)\n}\n",
            "must exit via `return`, `fail`, `break`, or `continue`",
        );
        check_err("fn bad() { break }\n", "only be used inside a loop");
    }

    #[test]
    fn rejects_shadowed_inner_block_mutation_and_owned_enum_move() {
        check_err(
            r#"
fn bad() {
    let mut xs = [1, 2]
    let p = &xs[0]
    {
        let p = 99
        xs.push(3)
        print(p)
    }
    print(*p)
}
"#,
            "while it is borrowed",
        );
        check_err(
            r#"
enum Msg { Text(body: str), Empty }
fn bad(m: Msg) {
    when m {
        Text(body) { print(&body) }
        Empty {}
    }
    print(&m)
}
"#,
            "use of moved value `m`",
        );
        check_err(
            r#"
struct User { name: str }
struct Wrap { u: User }
fn bad() {
    let w = Wrap(u: User(name: str("a")))
    let x = w.u
    print(&x.name)
}
"#,
            "cannot move non-copy field",
        );
    }

    #[test]
    fn rejects_all_round2_audit_bugs() {
        check_err(
            r#"
struct User { age: int }
fn oldest_mut(users: &mut [User]) -> &mut User {
    return &mut users[0]
}
fn bad() {
    let mut users = [User(age: 1)]
    let u = oldest_mut(&mut users)
    print(users[0].age)
    u.age = 5
}
"#,
            "while it is mutably borrowed",
        );

        check_ok(
            r#"
fn ok() -> int fails &str {
    let text = try read_file("a.log")
    return text.len() as int
}
"#,
        );

        check_err(
            r#"
fn mutate_idx(xs: &mut [int]) -> usize {
    xs.push(99)
    return 0
}
fn bad() {
    let mut xs = [1, 2]
    xs[mutate_idx(&mut xs)] = 10
}
"#,
            "while it is borrowed",
        );

        check_err(
            r#"
fn mutate_val(xs: &mut [int]) -> int {
    xs.push(99)
    return 1
}
fn bad() {
    let mut xs = [1, 2]
    xs.push(mutate_val(&mut xs))
}
"#,
            "while it is borrowed",
        );

        check_err(
            r#"
fn bad() {
    let mut x = 1
    print(&mut x, &mut x)
}
"#,
            "cannot borrow `x` multiple times in the same call",
        );
    }

    #[test]
    fn rejects_all_round3_soundness_audit_cases() {
        // bad03: push local ref then return list
        check_any_err(
            "fn bad() -> [&str] { let t = str(\"hi\"); let mut xs: [&str] = []; xs.push(&t); return xs }",
            "bad03_push_local_then_return_list",
        );
        // bad04: field assign local ref then return struct
        check_any_err(
            "struct V { s: &str }\nfn bad() -> V { let t = str(\"hi\"); let mut v = V(s: \"a\"); v.s = &t; return v }",
            "bad04_field_assign_local_then_return",
        );
        // bad05: helper call stores local ref then return list
        check_any_err(
            "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn bad() -> [&str] { let t = str(\"hi\"); let mut xs: [&str] = []; add(&mut xs, &t); return xs }",
            "bad05_call_stores_local_then_return",
        );
        // bad06: store inner-block field into struct then return
        check_any_err(
            "struct V { s: &str }\nfn bad() -> V { let mut v = V(s: \"a\"); { let t = str(\"hi\"); v.s = &t }; return v }",
            "bad06_block_field_then_return",
        );
        // bad07: `.copy()` on types containing borrows
        check_any_err(
            "struct V { s: &str }\nfn bad() -> V { let t = str(\"hi\"); let v = V(s: &t); return v.copy() }",
            "bad07_copy_struct_with_view",
        );
        // bad09, bad10, bad11, bad49: double-move / move-out-of-list in ternary, if, when
        check_any_err(
            "fn bad(c: bool) { let a = str(\"a\"); let b = str(\"b\"); let x = c ? a : b; print(&a, &x) }",
            "bad09_ternary_double_move",
        );
        check_any_err(
            "fn bad(c: bool) { let a = str(\"a\"); let b = str(\"b\"); let x = if c { a } else { b }; print(&a, &x) }",
            "bad10_if_expr_double_move",
        );
        check_any_err(
            "fn bad(c: bool) { let xs = [str(\"a\")]; let b = str(\"b\"); let x = c ? xs[0] : b; print(&x) }",
            "bad11_ternary_moves_out_of_list",
        );
        check_any_err(
            "fn bad(n: int) { let a = str(\"a\"); let b = str(\"b\"); let x = when n { 1 { a } _ { b } }; print(&a, &x) }",
            "bad49_when_expr_double_move",
        );
        // bad12, bad13, bad51: invalid casts
        check_any_err(
            "fn bad() { let s = str(\"hi\"); let b = s as str; print(&s, &b) }",
            "bad12_cast_same_type_copies_str",
        );
        check_any_err(
            "fn bad() -> &int { let x = 1; return (&x) as &int }",
            "bad13_cast_drops_lifetime",
        );
        check_any_err(
            "fn bad(x: int) -> char { return x as char }",
            "bad51_int_as_char",
        );
        // bad14: `else err` borrowing local escapes
        check_any_err(
            "fn f(s: &str) -> int fails &str { fail s }\nfn bad() -> &str { let m = str(\"e\"); let x = f(&m) else err { return err }; print(x); return \"ok\" }",
            "bad14_else_err_escapes",
        );
        // bad15: overwriting `&mut` enum while payload binding is live
        check_any_err(
            "enum E { A(s: str), B }\nfn bad(e: &mut E) { when e { A(s) { *e = E.B; print(s) } B {} } }",
            "bad15_when_mut_overwrite_payload",
        );
        // bad16 & bad17: write / push through inner `&mut` pointer inside wrapper struct
        check_any_err(
            "struct W { p: &mut &str }\nfn bad() { let mut s: &str = \"a\"; if true { let w = W(p: &mut s); let local = str(\"b\"); *w.p = &local }; print(s) }",
            "bad16_write_through_inner_pointer",
        );
        check_any_err(
            "struct W { xs: &mut [&str] }\nfn bad() { let mut xs: [&str] = []; if true { let w = W(xs: &mut xs); let local = str(\"b\"); w.xs.push(&local) }; print(xs[0]) }",
            "bad17_push_through_inner_pointer",
        );
        // bad18 & bad19: aliasing/forwarding `&mut` parameter
        check_any_err(
            "fn bad(a: &mut [&str]) { let p = &mut *a; let t = str(\"hi\"); p.push(&t) }",
            "bad18_alias_param_then_store_local",
        );
        check_any_err(
            "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn bad(xs: &mut [&str]) { let t = str(\"hi\"); add(xs, &t) }",
            "bad19_forward_param_to_storing_fn",
        );
        // bad21: `.take()` must preserve borrow lock
        check_any_err(
            "fn bad() { let mut x = 1; let mut opt: &mut int? = &mut x; let p = opt.take() else { return }; x = 2; print(*p) }",
            "bad21_take_drops_lock",
        );
        // bad22: `for` over `&mut [T]` parameter then push
        check_any_err(
            "fn bad(xs: &mut [int]) { for x in xs { xs.push(1); *x += 1 } }",
            "bad22_for_over_mut_param_then_push",
        );
        // bad23, bad24, bad25, bad48: loop back-edge, break, continue, while-cond move
        check_any_err(
            "fn bad() { let mut a = str(\"a\"); let mut r: &str = \"init\"; let mut i = 0; while i < 2 { print(r); a = str(\"b\"); r = &a; i += 1 } }",
            "bad23_loop_back_edge",
        );
        check_any_err(
            "fn bad(c: bool) { let mut a = str(\"a\"); let mut r: &str = \"init\"; while true { if c { r = &a; break } }; a = str(\"b\"); print(r) }",
            "bad24_break_drops_borrow",
        );
        check_any_err(
            "fn check_s(s: str) -> bool { return true }\nfn bad() { let s = str(\"a\"); while check_s(s) {} }",
            "bad25_move_in_while_condition",
        );
        check_any_err(
            "fn bad(c: bool) { let mut a = str(\"a\"); let mut r: &str = \"init\"; let mut i = 0; while i < 2 { if c { r = &a; i += 1; continue }; a = str(\"b\"); print(r); i += 1 } }",
            "bad48_continue_drops_borrow",
        );
        // bad28: `p.push(&s)` losing lock on `s` once `p` ends
        check_any_err(
            "fn drop_s(s: str) {}\nfn bad() { let mut xs: [&str] = []; let p = &mut xs; let s = str(\"hi\"); p.push(&s); drop_s(s); print(xs[0]) }",
            "bad28_p_push_loses_lock",
        );
        // bad29, bad30, bad31: dangling borrows of temporary owned strings & lists
        check_any_err(
            "fn bad() -> &str { return str(\"hi\").trim() }",
            "bad29_temp_trim_returned",
        );
        check_any_err(
            "fn bad() -> &str { return str(\"hi\")[0..2] }",
            "bad30_temp_slice_returned",
        );
        check_any_err(
            "struct U { s: str }\nfn make() -> [U] { return [U(s: str(\"a\"))] }\nfn bad() { let mut saved: &U? = none; for u in make() { saved = u }; let s = saved else { return }; print(&s.s) }",
            "bad31_loop_over_temp_escapes",
        );
        // bad33 & bad34: map key borrow escape and move tracking
        check_any_err(
            "fn bad() -> [&str: int] { let k = str(\"a\"); let mut m: [&str: int] = [:]; m[&k] = 1; return m }",
            "bad33_map_key_borrow",
        );
        check_any_err(
            "fn bad() { let k = str(\"a\"); let mut m: [str: int] = [:]; m[k] = 1; print(&k) }",
            "bad34_map_key_not_moved",
        );
        // bad35 (both by-value struct holding `&mut` AND temporary struct field mutation)
        check_any_err(
            "struct W { xs: &mut [&str] }\nfn sneak(w: W, s: &str) { w.xs.push(s) }\nfn bad() -> [&str] { let mut xs: [&str] = []; let t = str(\"hi\"); sneak(W(xs: &mut xs), &t); return xs }",
            "bad35_mut_field_by_value_struct",
        );
        check_any_err(
            "struct S { x: int }\nfn bad() { S(x: 1).x = 2 }",
            "bad35_temp_struct_field_assign",
        );
        // bad36 & bad37: push / mut-for through shared `&Holder` containing `&mut [int]`
        check_any_err(
            "struct H { xs: &mut [int] }\nfn bad(h: &H) { h.xs.push(1) }",
            "bad36_push_through_shared_ref",
        );
        check_any_err(
            "struct H { xs: &mut [int] }\nfn bad(h: &H) { for x in h.xs { *x = 1 } }",
            "bad37_for_mut_through_shared_ref",
        );
        // bad38: `&mut` stored through helper call must retain mutable lock
        check_any_err(
            "struct B { p: &mut int? }\nfn put(b: &mut B, p: &mut int) { b.p = p }\nfn bad() { let mut x = 1; let mut b = B(p: none); put(&mut b, &mut x); print(x); let q = &mut b.p else { return }; *q = 2 }",
            "bad38_mut_stored_as_shared_lock",
        );
        // bad39, bad40, bad41, bad42, bad43, bad46: cross-argument and RHS aliasing
        check_any_err(
            "fn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn f(a: &int, b: int) {}\nfn bad() { let mut xs = [1]; f(&xs[0], grow(&mut xs)) }",
            "bad39_arg_borrow_then_grow",
        );
        check_any_err(
            "fn consume(s: str) -> int { return 1 }\nfn f(a: &str, b: int) {}\nfn bad() { let s = str(\"a\"); f(&s, consume(s)) }",
            "bad40_arg_borrow_then_move",
        );
        check_any_err(
            "struct P { a: &int, b: int }\nfn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn bad() { let mut xs = [1]; let p = P(a: &xs[0], b: grow(&mut xs)); print(*p.a) }",
            "bad41_ctor_borrow_then_grow",
        );
        check_any_err(
            "fn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn bad() { let mut xs = [1]; print(&xs[0], grow(&mut xs)) }",
            "bad42_print_borrow_then_grow",
        );
        check_any_err(
            "fn mut_s(s: &mut str) -> usize { *s = str(\"x\"); return 1 }\nfn bad() { let mut s = str(\"hello\"); let sub = s.slice(0, mut_s(&mut s)) else \"\"; print(sub) }",
            "bad43_slice_arg_mutates_receiver",
        );
        check_any_err(
            "fn grow(xs: &mut [int]) -> int { xs.push(9); return 1 }\nfn bad() { let mut xs = [1]; xs[0] = grow(&mut xs) }",
            "bad46_assign_index_rhs_grows",
        );
        // bad44: lock through reborrow
        check_any_err(
            "fn bad() { let mut xs = [1]; let p = &mut xs; let r = &(*p)[0]; p.push(2); print(*r) }",
            "bad44_lock_through_reborrow",
        );
        // bad47: two-target `&mut` pointer invariance (both escape and secondary-target borrow lock)
        check_any_err(
            "fn bad(c: bool) { let mut outer: [&str] = []; if true { let mut inner: [&str] = []; let t = str(\"hi\"); let mut p = &mut inner; if c { p = &mut outer }; p.push(&t) }; print(outer[0]) }",
            "bad47_two_target_pointer",
        );
        check_any_err(
            "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn drop_s(s: str) {}\nfn bad(c: bool) { let mut a: [&str] = []; let mut b: [&str] = []; let t = str(\"x\"); let p = c ? &mut a : &mut b; add(p, &t); drop_s(t); print(b[0]) }",
            "bad47_two_target_pointer_ternary_lock",
        );
        check_any_err(
            "fn add(xs: &mut [&str], s: &str) { xs.push(s) }\nfn bad(c: bool) { let mut b: [&str] = []; if true { let mut a: [&str] = []; let t = str(\"x\"); let p = c ? &mut a : &mut b; add(p, &t) }; print(b[0]) }",
            "bad47_two_target_pointer_ternary_escape",
        );
    }

    #[test]
    fn rejects_temp_moves_and_handles_deep_nested_loops_fast() {
        // Stage 4/5b NEW 1: moving non-copy field/index out of a temporary must be rejected
        // (same rule as moving out of a variable's field/index).
        check_any_err(
            "struct U { n: str }\nfn mku() -> U { return U(n: str(\"a\")) }\nfn main() { let v = mku().n; print(&v) }",
            "mv_tmp_field",
        );
        check_any_err(
            "fn mkl() -> [str] { return [str(\"a\")] }\nfn main() { let v = mkl()[0]; print(&v) }",
            "mv_tmp_index",
        );
        check_any_err(
            "enum K { A(s: str), C }\nstruct U { k: K }\nfn mku() -> U { return U(k: K.A(str(\"a\"))) }\nfn main() { when mku().k { A(s) { print(&s) } C {} } }",
            "mv_tmp_when_field",
        );
        check_any_err(
            "struct U { n: str? }\nfn mku() -> U { return U(n: str(\"a\")) }\nfn main() { let v = mku().n else str(\"x\"); print(&v) }",
            "mv_tmp_field_else_owned",
        );

        // Stage 4/5b NEW 2: `let` must not store a reference/view unwrapped from a temporary place.
        check_any_err(
            "struct U { n: str? }\nfn mku() -> U { return U(n: str(\"a\")) }\nfn main() { let v = mku().n else { return }; print(v) }",
            "let_from_tmp_optfield_blk",
        );
        check_any_err(
            "fn mko() -> [str?] { return [str(\"a\"), none] }\nfn main() { let v = mko()[0] else { return }; print(v) }",
            "let_from_tmp_index_blk",
        );
        check_any_err(
            "struct U { n: str? }\nstruct W { u: U }\nfn mkw() -> W { return W(u: U(n: str(\"a\"))) }\nfn main() { let v = mkw().u.n else { return }; print(v) }",
            "let_from_tmp_nested_blk",
        );

        // 14 deeply nested loops with per-level borrow mutations must complete well under a second.
        let mut src = String::from("fn main() {\nlet s = str(\"a\")\nlet mut w0: &str = \"a\"\n");
        let depth = 14;
        for k in 0..depth {
            src.push_str(&format!(
                "for i{k} in 0..3 {{\nw{k} = &s\nprint(w{k})\nlet mut w{} : &str = \"a\"\n",
                k + 1
            ));
        }
        for _ in 0..depth {
            src.push_str("}\n");
        }
        src.push_str("print(w0)\n}\n");
        check_ok(&src);
    }

    #[test]
    fn str_keyed_maps_accept_strview_lookups_but_require_owned_str_for_insert() {
        check_ok(
            r#"
fn main() {
    let mut m: [str: int] = [str("a"): 10, str("b"): 20]
    let k = str("a")
    let has_v = m.contains("a")
    let has_s = m.contains(k)
    let v = m.get("a") else { return }
    print(has_v, has_s, v)
    m["a"] += 5
    let removed = m.remove("b") else -1
    print(m["a"], removed, &k)
}
"#,
        );
        // Inserting with `m["c"] = 3` still requires owned `str`.
        check_any_err(
            "fn main() { let mut m: [str: int] = [:]; m[\"c\"] = 3 }",
            "map_str_insert_requires_owned",
        );
        // Removing with a `&str` borrowed from the same map must still be rejected while locked.
        check_any_err(
            "fn main() { let mut m: [str: str] = [str(\"a\"): str(\"a\")]; let v = m.get(\"a\") else { return }; let _ = m.remove(v) }",
            "map_remove_with_self_borrow",
        );

        // Map key borrow-lock regressions: moving a key (or its owner) while the map place is used must fail.
        for (label, bad_src) in [
            (
                "map_key_compound_eat",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a-long-key\"): 1]; let k = str(\"a-long-key\"); m[k] += eat(k); print(m[\"a-long-key\"]) }",
            ),
            (
                "map_key_ref_compound_eat",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a-long-key\"): 1]; let k = str(\"a-long-key\"); m[&k] += eat(k) }",
            ),
            (
                "map_key_trim_compound_eat",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a-long-key\"): 1]; let k = str(\"a-long-key\"); m[k.trim()] += eat(k) }",
            ),
            (
                "map_key_field_assign_eat",
                "struct U { n: int }\nfn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: U] = [str(\"a\"): U(n: 1)]; let k = str(\"a\"); m[k].n = eat(k) }",
            ),
            (
                "map_key_list_push_eat",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: [int]] = [str(\"a\"): []]; let k = str(\"a\"); m[k].push(eat(k)) }",
            ),
            (
                "map_key_index_assign_eat",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut m: [str: [int]] = [str(\"a\"): [1]]; let k = str(\"a\"); m[k][0] = eat(k) }",
            ),
            (
                "map_key_owner_field_eat",
                "struct U { name: str }\nfn eatu(u: U) -> int { return u.name.len() as int }\nfn main() { let mut m: [str: int] = [str(\"a\"): 1]; let u = U(name: str(\"a\")); m[u.name] += eatu(u) }",
            ),
            (
                "map_key_mut_ref_field_push_eat",
                "struct B { xs: &mut [int] }\nfn eat(s: str) -> int { return s.len() as int }\nfn main() { let mut nums = [1]; let mut m: [str: B] = [str(\"a\"): B(xs: &mut nums)]; let k = str(\"a\"); m[k].xs.push(eat(k)) }",
            ),
        ] {
            check_any_err(bad_src, label);
        }
    }

    #[test]
    fn print_and_comparisons_lock_non_copy_operands_while_later_operands_run() {
        for (label, bad_src) in [
            (
                "x_print_eaten",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); print(j, eat(j)) }",
            ),
            (
                "x_print_field_eaten",
                "struct U { name: str }\nfn eatu(u: U) -> int { return u.name.len() as int }\nfn main() { let u = U(name: str(\"a-long-text-value\")); print(u.name, eatu(u)) }",
            ),
            (
                "x_print_item_eaten",
                "fn eatl(l: [str]) -> int { return l.len() as int }\nfn main() { let l = [str(\"a-long-text-value\")]; print(l[0], eatl(l)) }",
            ),
            (
                "x_print_item_popped",
                "fn main() { let mut l = [str(\"a-long-text-value\")]; print(l[0], (l.pop() else str(\"q\")).len()) }",
            ),
            (
                "x_print_map_removed",
                "fn main() { let mut m: [int: str] = [1: str(\"a-long-text-value\")]; print(m[1], (m.remove(1) else str(\"q\")).len()) }",
            ),
            (
                "x_print_reassigned",
                "fn main() { let mut j = str(\"a-long-text-value\"); print(j, if j.len() > 3 { j = str(\"other\"); 1 } else { 2 }) }",
            ),
            (
                "x_print_setmut",
                "fn chg(s: &mut str) -> int { *s = str(\"another-value\"); return 1 }\nfn main() { let mut j = str(\"a-long-text-value\"); print(j, chg(&mut j)) }",
            ),
            (
                "x_print_view_eaten",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); print(j.trim(), eat(j)) }",
            ),
            (
                "x_print_box_deref",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); let r = &j; print(*r, eat(j)) }",
            ),
            (
                "x_eq_eaten",
                "fn echo(s: str) -> str { return str(\"a-long-text-value\") }\nfn main() { let j = str(\"a-long-text-value\"); print(j == echo(j)) }",
            ),
            (
                "x_eq_field_eaten",
                "struct U { name: str }\nfn eatu(u: U) -> str { return str(\"a-long-text-value\") }\nfn main() { let u = U(name: str(\"a-long-text-value\")); print(u.name == eatu(u)) }",
            ),
            (
                "x_eq_list_eaten",
                "fn eatl(l: [str]) -> [str] { return [str(\"a-long-text-value\")] }\nfn main() { let l = [str(\"a-long-text-value\")]; print(l == eatl(l)) }",
            ),
            (
                "x_eq_struct_eaten",
                "struct U { name: str }\nfn eatu(u: U) -> U { return U(name: str(\"a-long-text-value\")) }\nfn main() { let u = U(name: str(\"a-long-text-value\")); print(u == eatu(u)) }",
            ),
            (
                "x_eq_map_eaten",
                "fn eatm(m: [str: int]) -> [str: int] { return [str(\"a-long-text-value\"): 1] }\nfn main() { let m: [str: int] = [str(\"a-long-text-value\"): 1]; print(m == eatm(m)) }",
            ),
            (
                "x_eq_opt_eaten",
                "fn eato(m: str?) -> str? { return str(\"a-long-text-value\") }\nfn main() { let m: str? = str(\"a-long-text-value\"); print(m == eato(m)) }",
            ),
            (
                "x_lt_eaten",
                "fn echo(s: str) -> str { return str(\"a-long-text-value\") }\nfn main() { let j = str(\"a-long-text-value\"); print(j < echo(j)) }",
            ),
            (
                "x_eq_popped",
                "fn main() { let mut l = [str(\"a-long-text-value\")]; print(l[0] == (l.pop() else str(\"q\")).copy()) }",
            ),
            (
                "x_eq_reassigned",
                "fn main() { let mut j = str(\"a-long-text-value\"); print(j == if j.len() > 3 { j = str(\"other\"); str(\"z\") } else { str(\"y\") }) }",
            ),
            (
                "x_eq_and_eaten",
                "fn eat(s: str) -> bool { return s.len() > 3 }\nfn main() { let j = str(\"a-long-text-value\"); let k = eat(j) && j == str(\"b\"); print(k) }",
            ),
            (
                "x_call_auto_borrow",
                "fn eat(s: str) -> int { return s.len() as int }\nfn two(a: &str, n: int) { print(a, n) }\nfn main() { let j = str(\"a-long-text-value\"); two(j, eat(j)) }",
            ),
            (
                "x_call_auto_borrow_list",
                "fn eatl(s: [str]) -> int { return s.len() as int }\nfn two(a: &[str], n: int) { print(a[0], n) }\nfn main() { let j = [str(\"a-long-text-value\")]; two(j, eatl(j)) }",
            ),
            (
                "x_lit_struct_view",
                "struct V { s: &str, n: int }\nfn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); let v = V(s: j, n: eat(j)); print(v.s) }",
            ),
            (
                "x_lit_list_view",
                "fn echo(s: str) -> &str { return \"q\" }\nfn main() { let j = str(\"a-long-text-value\"); let v: [&str] = [j, echo(j)]; print(v[0]) }",
            ),
            (
                "x_when_scrut_eaten",
                "fn eat(s: str) -> int { return s.len() as int }\nenum E { A(s: str), B }\nfn eate(e: E) -> int { return 1 }\nfn main() { let e = E.A(str(\"a-long-text-value\")); when e { A(s) { eate(e); print(s) } B { print(0) } } }",
            ),
            (
                "x_when_str_eaten_then_used",
                "fn eat(s: str) -> bool { return s.len() > 3 }\nfn main() { let j = str(\"a-long-text-value\"); when &j { \"x\" { print(1) } _ { let _ = eat(j); print(j) } } }",
            ),
            (
                "x_for_eaten",
                "fn eatl(l: [str]) -> int { return l.len() as int }\nfn main() { let l = [str(\"a-long-text-value\"), str(\"b\")]; for x in &l { eatl(l); print(x) } }",
            ),
            (
                "x_else_eaten",
                "fn eato(m: str?) -> &str { return \"q\" }\nfn two(a: &str, b: &str) { print(a, b) }\nfn main() { let m: str? = str(\"a-long-text-value\"); two(m else \"z\", eato(m)) }",
            ),
            (
                "x_slice_eaten",
                "fn eatn(s: str) -> usize { return 3 }\nfn main() { let j = str(\"a-long-text-value\"); print(j.slice(0, eatn(j)) else \"n\") }",
            ),
            (
                "x_contains_eaten",
                "fn echo(s: str) -> str { return s }\nfn eatm(m: [str: int]) -> str { return str(\"a\") }\nfn main() { let m: [str: int] = [str(\"a-long-text-value\"): 1]; print(m.contains(eatm(m))) }",
            ),
            (
                "x_index_eaten",
                "fn eatl(l: [str]) -> usize { return 0 }\nfn main() { let l = [str(\"a-long-text-value\")]; print(l[eatl(l)]) }",
            ),
            (
                "x_concat",
                "fn eat(s: str) -> &str { return \"q\" }\nfn main() { let j = str(\"a-long-text-value\"); print(j.trim() == eat(j)) }",
            ),
            (
                "x_tern_print",
                "fn eat(s: str) -> int { return s.len() as int }\nfn main() { let j = str(\"a-long-text-value\"); print(j.len() > 2 ? j.trim() : \"n\", eat(j)) }",
            ),
            (
                "x_field_of_field",
                "struct A { b: B }\nstruct B { name: str }\nfn eatb(b: A) -> int { return 1 }\nfn main() { let a = A(b: B(name: str(\"a-long-text-value\"))); print(a.b.name, eatb(a)) }",
            ),
            (
                "x_int_deref",
                "fn eatl(l: [int]) -> int { return l.len() as int }\nfn main() { let l = [5, 6]; let p = &l[0]; print(*p + eatl(l), 1); print(*p) }",
            ),
            (
                "x_is_none",
                "fn eato(m: str?) -> bool { return true }\nfn main() { let m: str? = str(\"a-long-text-value\"); print(m != none && eato(m), m == none) }",
            ),
            (
                "x_param_mut_deref_print",
                "fn chg(s: &mut str) -> int { *s = str(\"other-long-str\"); return 1 }\nfn f(r: &mut str) { print(*r, chg(r)) }\nfn main() { let mut s = str(\"a-long-text-value\"); f(&mut s) }",
            ),
            (
                "x_param_mut_deref_eq",
                "fn chg(s: &mut str) -> str { *s = str(\"other-long-str\"); return str(\"x\") }\nfn f(r: &mut str) { print(*r == chg(r)) }\nfn main() { let mut s = str(\"a-long-text-value\"); f(&mut s) }",
            ),
            (
                "x_opt_ref_eq_eaten",
                "fn eat(s: str) -> &str? { return none }\nfn main() { let j = str(\"a-long-text-value\"); let r: &str? = &j; print(r == eat(j)) }",
            ),
        ] {
            check_any_err(bad_src, label);
        }
    }

    #[test]
    fn fixed_arrays_enforce_stack_borrows_sizes_and_moves() {
        // Valid array idioms
        check_ok(
            r#"
struct Holder { name: str, nums: [int; 2] }
fn sum3(a: &[int; 3]) -> int {
    let mut s = 0
    for x in a { s += x }
    return s
}
fn add_to(arr: &mut [[str]; 2], s: &str) {
    arr[0].push(s.copy())
}
fn main() {
    let a: [int; 3] = [1, 2, 3]
    let b = a
    print(sum3(&a), sum3(&b))
    let buf = [0u8; 256]
    let empty: [int; 0] = []
    print(buf.len(), empty.is_empty())
    let opt: [int; 2]? = none
    let fb = opt else [4, 5]
    print(fb)
    let opt_elems: [int?; 3] = if true { [none; 3] } else { [1, 2, 3] }
    print(opt_elems.len())
    {
        let arr: [str; 2] = [str("a"), str("b")]
        let mut xs: [[str; 2]] = []
        xs.push(arr)
    }
    let mut lists: [[str]; 2] = [[], []]
    add_to(&mut lists, "hi")
}
"#,
        );

        // All unsafe or invalid array patterns must be rejected
        for (label, bad_src) in [
            (
                "arr_stack_escape_int",
                "fn main() { let mut r: &int? = none; if true { let a: [int; 2] = [1, 2]; r = &a[0] }; print(r) }",
            ),
            (
                "arr_stack_escape_user",
                "struct U { name: str }\nfn main() { let mut r: &U? = none; if true { let a: [U; 1] = [U(name: str(\"hi\"))]; r = &a[0] }; print(r) }",
            ),
            (
                "arr_stack_escape_str",
                "fn main() { let mut r: &str = \"\"; if true { let a: [str; 2] = [str(\"hi\"), str(\"yo\")]; r = &a[0] }; print(r) }",
            ),
            (
                "arr_stack_escape_get",
                "fn main() { let mut r: &str? = none; if true { let a: [str; 2] = [str(\"hi\"), str(\"yo\")]; r = a.get(0) }; print(r) }",
            ),
            (
                "arr_stack_escape_for_ref",
                "fn main() { let mut r: &str = \"\"; if true { let a: [str; 2] = [str(\"hi\"), str(\"yo\")]; for s in &a { r = s } }; print(r) }",
            ),
            (
                "arr_stack_escape_for_mut",
                "fn main() { let mut r: &int? = none; if true { let mut a: [int; 2] = [1, 2]; for x in &mut a { r = x } }; print(r) }",
            ),
            (
                "arr_return_local_ref",
                "fn bad() -> &int { let a: [int; 2] = [1, 2]; return &a[0] }\nfn main() {}",
            ),
            (
                "arr_move_while_borrowed",
                "fn eat(a: [str; 2]) -> usize { return a.len() }\nfn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; let r = &a[0]; let _ = eat(a); print(r) }",
            ),
            (
                "arr_repeat_non_copy_str",
                "fn main() { let a = [str(\"hi\"); 2]; print(a) }",
            ),
            (
                "arr_repeat_non_copy_struct",
                "struct S { x: int }\nfn main() { let a = [S(x: 1); 2]; print(a.len()) }",
            ),
            (
                "arr_repeat_non_copy_mut_ref",
                "fn main() { let mut x = 1; let a = [&mut x; 2]; print(a.len()) }",
            ),
            (
                "arr_move_elem_out",
                "fn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; let s = a[0]; print(s) }",
            ),
            (
                "arr_print_elem_eat",
                "fn eat(a: [str; 2]) -> usize { return a.len() }\nfn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; print(a[0], eat(a)) }",
            ),
            (
                "arr_eq_eat",
                "fn echo(a: [str; 2]) -> [str; 2] { return [str(\"x\"), str(\"y\")] }\nfn main() { let a: [str; 2] = [str(\"a\"), str(\"b\")]; print(a == echo(a)) }",
            ),
            (
                "arr_assign_eat",
                "fn eat(a: [str; 2]) -> str { return str(\"x\") }\nfn main() { let mut a: [str; 2] = [str(\"a\"), str(\"b\")]; a[0] = eat(a) }",
            ),
            (
                "arr_compound_mut_self",
                "fn mut_a(a: &mut [int; 3]) -> int { a[0] = 9; return 1 }\nfn main() { let mut a: [int; 3] = [1, 2, 3]; a[0] += mut_a(&mut a) }",
            ),
            (
                "arr_const_oob",
                "fn main() { let a: [int; 3] = [1, 2, 3]; print(a[3]) }",
            ),
            (
                "arr_const_oob_zero",
                "fn main() { let a: [int; 0] = []; print(a[0]) }",
            ),
            (
                "arr_wrong_len",
                "fn main() { let a: [int; 2] = [1, 2, 3]; print(a) }",
            ),
            (
                "arr_infinite_size_direct",
                "struct N { xs: [N; 2] }\nfn main() {}",
            ),
            (
                "arr_infinite_size_indirect",
                "struct A { b: B }\nstruct B { xs: [A; 2] }\nfn main() {}",
            ),
            (
                "arr_too_large_nested",
                "fn main() { let a = [[0u8; 2048]; 2048]; print(a.len()) }",
            ),
            (
                "arr_too_large_struct",
                "struct Big { d: [u8; 65536] }\nfn f(x: &[Big; 100]) { print(x.len()) }\nfn main() {}",
            ),
            (
                "arr_ref_to_list_ref",
                "fn f(xs: &[int]) { print(xs.len()) }\nfn main() { let a: [int; 3] = [1, 2, 3]; f(&a) }",
            ),
            (
                "arr_no_push",
                "fn main() { let mut a: [int; 2] = [1, 2]; a.push(3) }",
            ),
            (
                "arr_repeat_borrow_lock",
                "fn eat(s: str) -> usize { return s.len() }\nfn main() { let s = str(\"long\"); let a = [&s; 2]; let _ = eat(s); print(a[0]) }",
            ),
            (
                "arr_struct_total_too_big",
                "struct S { a: [u8; 2000000], b: [u8; 2000000], c: [u8; 2000000], d: [u8; 2000000], e: [u8; 2000000] }\nfn main() {}",
            ),
        ] {
            check_any_err(bad_src, label);
        }
    }

    #[test]
    fn borrow_stored_in_callers_data_stays_locked_until_the_function_ends() {
        const PRE: &str = "struct Holder { view: &int }\nstruct Out { to: &mut [&int] }\nfn put(l: &[int], out: &mut [&int] from l) { out.push(&l[0]) }\nfn first(v: &mut [&int]) -> &mut &int { return &mut v[0] }\n";
        for (label, func) in [
            ("push", "fn f(l: &mut [int], out: &mut [&int] from l) { out.push(&l[0]); l.push(1) }"),
            ("whole list", "fn f(l: &mut [int], out: &mut [&[int]] from l) { out.push(&*l); l.push(1) }"),
            ("pop", "fn f(l: &mut [[int]], out: &mut [&[int]] from l) { out.push(&l[0]); let x = l.pop() else { return }; print(x.len()) }"),
            ("field", "fn f(l: &mut [int], out: &mut Holder from l) { out.view = &l[0]; l.push(1) }"),
            ("map", "fn f(l: &mut [int], out: &mut [int: &int] from l) { out[1] = &l[0]; l.push(1) }"),
            ("call", "fn f(l: &mut [int], out: &mut [&int] from l) { put(l, out); l.push(1) }"),
            ("moved pointer", "fn f(l: &mut [int], out: &mut [&int] from l) { let o = out; o.push(&l[0]); l.push(1) }"),
            ("inner block", "fn f(l: &mut [int], out: &mut [&int] from l) { if true { let o = &mut *out; o.push(&l[0]) }; l.push(1) }"),
            ("by value", "fn f(l: &mut [int], o: Out from l) { o.to.push(&l[0]); l.push(1) }"),
            ("returned pointer", "fn f(l: &mut [int], out: &mut [&int] from l) { let s = first(out); *s = &l[0]; l.push(1) }"),
            ("mutable", "fn f(l: &mut [int], out: &mut [&mut int] from l) { out.push(&mut l[0]); l[0] = 5 }"),
        ] {
            let src = format!("{PRE}{func}\nfn main() {{}}").replace("; ", "\n").replace("{ ", "{\n");
            check_any_err(&src, label);
        }
        for func in [
            "fn f(l: &mut [int], out: &mut [&int] from l) { l.push(1); out.push(&l[0]); print(l.len()) }",
            "fn f(l: &mut [int], out: &mut [&int] from l) { if l.len() > 3 { out.push(&l[0]); return }; l.push(1) }",
            "fn f(l: &mut [str], out: &mut [str]) { out.push(l[0].copy()); l.push(\"b\".copy()) }",
            "fn f(l: &[int], out: &mut [&int] from l) { out.push(&l[0]); out.push(&l[1]); print(l.len()) }",
        ] {
            check_ok(&format!("{PRE}{func}\nfn main() {{}}").replace("}; ", "}\n").replace("; ", "\n").replace("{ ", "{\n"));
        }
        check_ok(
            "struct B { n: str }\nfn touch(b: &mut B) { b.n = str(\"ok\") }\nfn main() { let mut ob = B(n: str(\"x\")); if true { let mut v1 = [str(\"a\")]; let v2 = &mut v1; ob.n = v2.pop() else { return } }; touch(&mut ob) }",
        );
    }

    #[test]
    fn recursive_types_loop_reassign_self_move_and_fast_mutual_types() {
        // 1. All valid automatic recursive types + loop move-then-reassign
        let reg = check_ok(
            r#"
struct Node { value: int, next: Node? }
struct BTree { value: int, left: BTree?, right: BTree? }
struct Tree { n: int, kids: [Tree] }
struct MNode { v: int, next: [int: MNode] }
struct PairArr { xs: [PairArr?; 2] }
struct MutA { b: MutB }
struct MutB { a: MutA? }
struct Arg { val: Expr }
enum Expr {
    Num(int),
    Add(Expr, Expr),
    Opt(Expr?),
    Call([Arg]),
    Pair([Expr; 2]),
}

fn grow(s: str) -> str { return s }

fn main() {
    let mut head: Node? = none
    for i in 0..5 {
        head = Node(value: i, next: head)
    }
    let mut t = Tree(n: 0, kids: [])
    for i in 1..5 {
        t = Tree(n: i, kids: [t])
    }
    let mut s = str("hi")
    for i in 0..3 {
        s = grow(s)
    }
    let mut cur = head.take()
    while cur.is_some() {
        let mut node = cur.take() else { break }
        cur = node.next.take()
    }
    let e = Expr.Add(Expr.Num(1), Expr.Opt(Expr.Call([Arg(val: Expr.Pair([Expr.Num(2), Expr.Num(3)]))])))
    let a = MutA(b: MutB(a: none))
    let pa = PairArr(xs: [none, none])
    let mn = MNode(v: 1, next: [:])
    let bt = BTree(value: 1, left: none, right: none)
    print(s, t.n, a.b.a.is_none(), pa.xs.len(), mn.v, bt.value, e == e)
}
"#,
        );
        // Verify boxing policy: `Tree?` and `MNode?` are NOT boxed because they recurse through `[T]`/`[K: T]`.
        assert!(reg.is_boxed_optional(&Type::Struct("Node".into())));
        assert!(reg.is_boxed_optional(&Type::Struct("BTree".into())));
        assert!(reg.is_boxed_optional(&Type::Struct("PairArr".into())));
        assert!(reg.is_boxed_optional(&Type::Struct("MutA".into())));
        assert!(reg.is_boxed_optional(&Type::Enum("Expr".into())));
        assert!(!reg.is_boxed_optional(&Type::Struct("Tree".into())));
        assert!(!reg.is_boxed_optional(&Type::Struct("MNode".into())));
        assert!(!reg.is_boxed_optional(&Type::Ref {
            mutable: false,
            inner: Box::new(Type::Struct("Node".into())),
        }));

        // 2. Unconstructible recursive types (no base case) and unbreakable inline cycles must be rejected
        for (label, bad_src) in [
            ("uninhabited_enum_self", "enum E { X(E) }\nfn main() {}"),
            ("uninhabited_enum_arr", "enum E { A([E; 2]) }\nfn main() {}"),
            ("uninhabited_mutual", "struct A { e: E }\nenum E { X(A) }\nfn main() {}"),
            ("infinite_size_direct", "struct Bad { x: Bad }\nfn main() {}"),
            ("infinite_size_mutual", "struct A { b: B }\nstruct B { a: A }\nfn main() {}"),
            ("infinite_size_arr", "struct N { n: [N; 2] }\nfn main() {}"),
        ] {
            check_any_err(bad_src, label);
        }

        // 3. Self-cycles via assignment/push/map must be rejected (cannot move container into itself)
        for (label, bad_src) in [
            (
                "self_assign_next",
                "struct Node { v: int, next: Node? }\nfn main() { let mut n = Node(v: 1, next: none); n.next = n }",
            ),
            (
                "self_push_tree",
                "struct Tree { n: int, kids: [Tree] }\nfn main() { let mut t = Tree(n: 1, kids: []); t.kids.push(t) }",
            ),
            (
                "self_map_set",
                "struct MNode { v: int, next: [int: MNode] }\nfn main() { let mut m = MNode(v: 1, next: [:]); m.next[0] = m }",
            ),
        ] {
            check_any_err(bad_src, label);
        }

        // 4. `when` on `&mut Expr` must reject overwriting `*e` while payload binding `a` or `b` is live
        check_any_err(
            r#"
enum Expr { Num(int), Add(Expr, Expr) }
fn bad(e: &mut Expr) {
    when e {
        Add(a, b) {
            *e = Expr.Num(0)
            print(a == b)
        }
        Num(n) { print(n) }
    }
}
fn main() {}
"#,
            "when_mut_expr_overwrite_while_bound",
        );
        // Overwriting `*e` AFTER `a` and `b` are no longer used is safe (NLL)!
        check_ok(
            r#"
enum Expr { Num(int), Add(Expr, Expr) }
fn ok(e: &mut Expr) {
    when e {
        Add(a, b) {
            print(a == b)
            *e = Expr.Num(0)
        }
        Num(n) { print(n) }
    }
}
fn main() {}
"#,
        );

        // 5. `while` condition moving a variable even when body reassigns it must be rejected
        // because when the condition returns `false`, the body does not run!
        check_any_err(
            r#"
fn stop(s: str) -> bool { return s.len() > 100 }
fn main() {
    let mut s = str("hi")
    while stop(s) {
        s = str("reborn")
    }
    print(s)
}
"#,
            "while_cond_move_used_after_loop",
        );

        // 6. Non-exponential type walks: 15 mutually recursive structs referencing each other via lists
        // must type-check in milliseconds (previously >50s at 12 structs).
        let mut mutual = String::new();
        for i in 0..15 {
            mutual.push_str(&format!("struct T{i} {{\n"));
            for j in 0..15 {
                mutual.push_str(&format!("    f{j}: [T{j}]\n"));
            }
            mutual.push_str("}\n");
        }
        mutual.push_str("fn main() { let x = T0(");
        for j in 0..15 {
            if j > 0 {
                mutual.push_str(", ");
            }
            mutual.push_str(&format!("f{j}: []"));
        }
        mutual.push_str("); print(x.f0.len()) }\n");
        let start = std::time::Instant::now();
        check_ok(&mutual);
        assert!(
            start.elapsed().as_secs_f64() < 1.0,
            "15 mutually recursive structs took too long: {:?}",
            start.elapsed()
        );
    }
}
