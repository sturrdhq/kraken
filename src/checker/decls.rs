use super::*;

pub(super) struct ProgramChecker {
    pub(super) registry: TypeRegistry,
    pub(super) diagnostics: Vec<Diagnostic>,
}

impl ProgramChecker {
    pub(super) fn new() -> Self {
        Self {
            registry: TypeRegistry::default(),
            diagnostics: Vec::new(),
        }
    }

    pub(super) fn error(&mut self, msg: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(msg, span));
    }

    pub(super) fn check_program(&mut self, program: &Program) {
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

    pub(super) fn is_builtin_type_name(name: &str) -> bool {
        IntType::from_name(name).is_some()
            || FloatType::from_name(name).is_some()
            || matches!(name, "char" | "bool" | "str" | "void")
    }

    pub(super) fn collect_type_names(&mut self, program: &Program) {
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

    pub(super) fn resolve_declarations(&mut self, program: &Program) {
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
    pub(super) fn declare_fn(&mut self, f: &FnDecl, seen_fns: &mut HashSet<String>) {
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
    pub(super) fn resolve_from_clauses(&mut self, program: &Program) {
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
    pub(super) fn resolve_from(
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
            for (i, field) in path.fields.iter().enumerate() {
                if !known {
                    break;
                }
                let base = match &ty {
                    Type::Ref { inner, .. } if i == 0 => &**inner,
                    other => other,
                };
                if matches!(base, Type::Ref { .. }) {
                    // The caller can't tell apart the fields of data behind a second pointer.
                    let mut shorter = path.clone();
                    shorter.fields.truncate(i);
                    self.error(
                        format!("a `from` can't look inside the pointer `{shorter}`: write `from {shorter}`"),
                        path.span,
                    );
                    known = false;
                    break;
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

    pub(super) fn resolve_value_type(&mut self, te: &TypeExpr) -> Type {
        resolve_type_with_registry(&self.registry, te, false, &mut self.diagnostics)
    }

    pub(super) fn resolve_return_type(&mut self, te: &TypeExpr) -> Type {
        resolve_type_with_registry(&self.registry, te, true, &mut self.diagnostics)
    }

    /// Deterministically rejects infinite-size recursive value types (cycles that do not pass
    /// through an optional `T?`, enum payload, `[T]`, `[K: V]`, or pointer) and uninhabited
    /// recursive types that have no finite base case.
    pub(super) fn check_recursive_value_types(&mut self, program: &Program) {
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

    pub(super) fn type_reaches_self_post_box(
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

    pub(super) fn type_reaches_any_inline(&self, start: &str, targets: &HashSet<String>) -> bool {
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

    pub(super) fn check_top_level_array_sizes(&mut self, program: &Program) {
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

pub(super) fn check_array_size_limits(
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

pub(super) fn resolve_type_with_registry(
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
