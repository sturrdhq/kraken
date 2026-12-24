use crate::ast::*;
use crate::span::{Diagnostic, Span};
use crate::token::{IntSuffix, Token, TokenKind};

const MAX_DEPTH: usize = 128;
const MAX_ARRAY_LEN: usize = 16_777_216;

/// Parses a slice of tokens produced by the lexer into a Kraken `Program`.
pub fn parse(tokens: &[Token]) -> Result<Program, Vec<Diagnostic>> {
    let (program, diagnostics) = parse_with_recovery(tokens);
    if diagnostics.is_empty() {
        Ok(program)
    } else {
        Err(diagnostics)
    }
}

/// Parses tokens while collecting diagnostics and returning a partial AST on syntax errors.
#[allow(dead_code)]
pub fn parse_with_recovery(tokens: &[Token]) -> (Program, Vec<Diagnostic>) {
    let mut parser = Parser::new(tokens);
    let program = parser.parse_program();
    (program, parser.diagnostics)
}

/// The name and type parameters of the struct or enum that a method is written inside.
type Owner<'a> = (&'a str, &'a [Ident]);

struct Parser<'a> {
    tokens: &'a [Token],
    pos: usize,
    depth: usize,
    depth_exceeded: bool,
    diagnostics: Vec<Diagnostic>,
}

impl<'a> Parser<'a> {
    fn new(tokens: &'a [Token]) -> Self {
        Self {
            tokens,
            pos: 0,
            depth: 0,
            depth_exceeded: false,
            diagnostics: Vec::new(),
        }
    }

    fn enter_depth(&mut self) -> Result<(), ()> {
        if self.depth >= MAX_DEPTH {
            if !self.depth_exceeded {
                self.depth_exceeded = true;
                let span = self.peek().span;
                self.error(
                    format!("nesting depth limit exceeded (maximum {MAX_DEPTH})"),
                    span,
                );
            }
            return Err(());
        }
        self.depth += 1;
        Ok(())
    }

    fn peek(&self) -> &Token {
        self.tokens
            .get(self.pos)
            .unwrap_or_else(|| self.tokens.last().expect("token stream must end with Eof"))
    }

    fn peek_kind(&self) -> &TokenKind {
        &self.peek().kind
    }

    fn peek_at(&self, offset: usize) -> &Token {
        self.tokens
            .get(self.pos + offset)
            .unwrap_or_else(|| self.tokens.last().expect("token stream must end with Eof"))
    }

    fn prev_span(&self) -> Span {
        if self.pos > 0 {
            self.tokens[self.pos - 1].span
        } else {
            Span::default()
        }
    }

    fn is_eof(&self) -> bool {
        matches!(self.peek_kind(), TokenKind::Eof)
    }

    fn bump(&mut self) -> Token {
        let tok = self.peek().clone();
        if !self.is_eof() {
            self.pos += 1;
        }
        tok
    }

    fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.peek_kind() == kind {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect(&mut self, expected: &TokenKind, label: &str) -> Result<Token, ()> {
        if self.peek_kind() == expected {
            Ok(self.bump())
        } else {
            let tok = self.peek().clone();
            self.error(
                format!("expected {label}, found {}", tok.kind.describe()),
                tok.span,
            );
            Err(())
        }
    }

    fn expect_ident(&mut self, label: &str) -> Result<Ident, ()> {
        let tok = self.peek().clone();
        if let TokenKind::Ident(name) = tok.kind {
            self.bump();
            Ok(Ident::new(name, tok.span))
        } else {
            self.error(
                format!("expected {label}, found {}", tok.kind.describe()),
                tok.span,
            );
            Err(())
        }
    }

    fn skip_newlines(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline) {
            self.bump();
        }
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon) {
            self.bump();
        }
    }

    fn error(&mut self, message: impl Into<String>, span: Span) {
        self.diagnostics.push(Diagnostic::error(message, span));
    }

    fn sync_top_level(&mut self) {
        while !self.is_eof() {
            match self.peek_kind() {
                TokenKind::Struct | TokenKind::Enum | TokenKind::Fn => return,
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn sync_stmt(&mut self) {
        while !self.is_eof() {
            match self.peek_kind() {
                TokenKind::LBrace => {
                    self.skip_balanced_braces();
                    self.skip_separators();
                    return;
                }
                TokenKind::Newline | TokenKind::Semicolon => {
                    self.skip_separators();
                    return;
                }
                TokenKind::RBrace => return,
                _ => {
                    self.bump();
                }
            }
        }
    }

    fn skip_balanced_braces(&mut self) {
        let mut depth = 0usize;
        while !self.is_eof() {
            match self.peek_kind() {
                TokenKind::LBrace => {
                    depth += 1;
                    self.bump();
                }
                TokenKind::RBrace => {
                    self.bump();
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return;
                    }
                }
                _ => {
                    self.bump();
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Top-level items
    // -------------------------------------------------------------------------

    fn parse_program(&mut self) -> Program {
        let mut items = Vec::new();
        self.skip_separators();

        while !self.is_eof() && !self.depth_exceeded {
            let before = self.pos;
            match self.parse_item() {
                Ok(item) => items.push(item),
                Err(()) => {
                    if self.depth_exceeded {
                        break;
                    }
                    if self.pos == before && !self.is_eof() {
                        self.bump();
                    }
                    self.sync_top_level();
                }
            }
            self.skip_separators();
        }

        Program { items }
    }

    fn parse_item(&mut self) -> Result<Item, ()> {
        match self.peek_kind() {
            TokenKind::Struct => Ok(Item::Struct(self.parse_struct()?)),
            TokenKind::Enum => Ok(Item::Enum(self.parse_enum()?)),
            TokenKind::Fn => Ok(Item::Fn(self.parse_fn(None)?)),
            _ => {
                let tok = self.peek().clone();
                self.error(
                    format!(
                        "expected top-level declaration (`struct`, `enum`, or `fn`), found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                Err(())
            }
        }
    }

    fn parse_struct(&mut self) -> Result<StructDecl, ()> {
        let start = self.expect(&TokenKind::Struct, "`struct`")?.span;
        let name = self.expect_ident("struct name")?;
        let type_params = self.parse_type_params()?;
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();

        let mut fields = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.peek_kind(), TokenKind::Fn) {
                self.parse_method((&name.name, &type_params), &mut methods)?;
                continue;
            }
            self.reject_after_methods("fields", &methods);
            let field_name = self.expect_ident("field name")?;
            self.expect(&TokenKind::Colon, "`:`")?;
            let ty = self.parse_type()?;
            let span = field_name.span.merge(ty.span);
            fields.push(Field {
                name: field_name,
                ty,
                span,
            });

            if self.eat(&TokenKind::Comma)
                || matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon)
            {
                self.skip_separators();
            } else if !matches!(self.peek_kind(), TokenKind::RBrace) {
                let tok = self.peek().clone();
                self.error(
                    format!(
                        "expected newline, `,`, or `}}` after field, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                return Err(());
            }
        }

        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(StructDecl {
            name,
            type_params,
            fields,
            methods,
            span: start.merge(end),
        })
    }

    /// Parses one function inside a `struct` or `enum`.
    ///
    /// A mistake inside it skips to the next method or the closing `}`, so the rest of the type is
    /// still read.
    fn parse_method(&mut self, owner: Owner<'_>, methods: &mut Vec<FnDecl>) -> Result<(), ()> {
        match self.parse_fn(Some(owner)) {
            Ok(method) => methods.push(method),
            Err(()) if self.depth_exceeded => return Err(()),
            Err(()) => self.sync_method(),
        }
        self.skip_separators();
        Ok(())
    }

    fn sync_method(&mut self) {
        while !self.is_eof() {
            match self.peek_kind() {
                TokenKind::Fn | TokenKind::RBrace | TokenKind::Struct | TokenKind::Enum => return,
                TokenKind::LBrace => self.skip_balanced_braces(),
                _ => {
                    self.bump();
                }
            }
        }
    }

    /// Fields and variants go first, so every type reads the same way: its data, then its methods.
    fn reject_after_methods(&mut self, what: &str, methods: &[FnDecl]) {
        if !methods.is_empty() && matches!(self.peek_kind(), TokenKind::Ident(_)) {
            let span = self.peek().span;
            self.error(format!("{what} go before the methods"), span);
        }
    }

    fn parse_enum(&mut self) -> Result<EnumDecl, ()> {
        let start = self.expect(&TokenKind::Enum, "`enum`")?.span;
        let name = self.expect_ident("enum name")?;
        let type_params = self.parse_type_params()?;
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();

        let mut variants = Vec::new();
        let mut methods = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof) {
            if matches!(self.peek_kind(), TokenKind::Fn) {
                self.parse_method((&name.name, &type_params), &mut methods)?;
                continue;
            }
            self.reject_after_methods("variants", &methods);
            let var_name = self.expect_ident("variant name")?;
            let mut fields = Vec::new();
            let mut end = var_name.span;

            if self.eat(&TokenKind::LParen) {
                while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                    let field = if matches!(self.peek_kind(), TokenKind::Ident(_))
                        && matches!(self.peek_at(1).kind, TokenKind::Colon)
                    {
                        let fname = self.expect_ident("variant field name")?;
                        self.expect(&TokenKind::Colon, "`:`")?;
                        let ty = self.parse_type()?;
                        let span = fname.span.merge(ty.span);
                        VariantField {
                            name: Some(fname),
                            ty,
                            span,
                        }
                    } else {
                        let ty = self.parse_type()?;
                        let span = ty.span;
                        VariantField {
                            name: None,
                            ty,
                            span,
                        }
                    };
                    fields.push(field);

                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                }
                end = self.expect(&TokenKind::RParen, "`)`")?.span;
            }

            variants.push(EnumVariant {
                name: var_name.clone(),
                fields,
                span: var_name.span.merge(end),
            });

            if self.eat(&TokenKind::Comma)
                || matches!(self.peek_kind(), TokenKind::Newline | TokenKind::Semicolon)
            {
                self.skip_separators();
            } else if !matches!(self.peek_kind(), TokenKind::RBrace) {
                let tok = self.peek().clone();
                self.error(
                    format!(
                        "expected newline, `,`, or `}}` after enum variant, found {}",
                        tok.kind.describe()
                    ),
                    tok.span,
                );
                return Err(());
            }
        }

        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(EnumDecl {
            name,
            type_params,
            variants,
            methods,
            span: start.merge(end),
        })
    }

    /// Parses a function. `owner` is the struct or enum it is written inside, if any.
    fn parse_fn(&mut self, owner: Option<Owner<'_>>) -> Result<FnDecl, ()> {
        let start = self.expect(&TokenKind::Fn, "`fn`")?.span;

        let name = self.expect_ident("function name")?;
        let type_params = self.parse_type_params()?;
        self.expect(&TokenKind::LParen, "`(`")?;

        let mut params = Vec::new();
        let mut has_self = false;
        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            if self.at_self_param() {
                let param = self.parse_self_param(owner)?;
                if owner.is_none() {
                    self.error(
                        "`self` can only be used in a function written inside a `struct` or `enum`",
                        param.name.span,
                    );
                } else if !params.is_empty() {
                    self.error("`self` must be the first parameter", param.name.span);
                } else {
                    has_self = true;
                }
                params.push(param);
            } else {
                let pname = self.expect_ident("parameter name")?;
                self.expect(&TokenKind::Colon, "`:`")?;
                let ty = self.parse_type()?;
                let from = self.parse_from(true)?;
                let end = from.last().map_or(ty.span, |f| f.span);
                if pname.name == "self" {
                    self.error(
                        "`self` has no type after it: write `&self`, `&mut self` or `self`",
                        pname.span,
                    );
                }
                params.push(Param {
                    span: pname.span.merge(end),
                    name: pname,
                    ty,
                    from,
                });
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RParen, "`)`")?;

        let (mut return_type, mut return_from) = (None, Vec::new());
        if self.eat(&TokenKind::Arrow) {
            return_type = Some(self.parse_type()?);
            return_from = self.parse_from(false)?;
        }

        let (mut error_type, mut error_from) = (None, Vec::new());
        if self.eat(&TokenKind::Fails) {
            error_type = Some(self.parse_type()?);
            error_from = self.parse_from(false)?;
        }

        self.skip_newlines();
        let body = self.parse_block()?;
        let span = start.merge(body.span);

        Ok(FnDecl {
            name,
            type_params,
            owner: owner.map(|(name, _)| name.to_string()),
            has_self,
            params,
            return_type,
            return_from,
            error_type,
            error_from,
            body,
            span,
        })
    }

    /// Parses the optional `[T, U]` after the name of a struct, enum or function.
    fn parse_type_params(&mut self) -> Result<Vec<Ident>, ()> {
        let mut params: Vec<Ident> = Vec::new();
        if !matches!(self.peek_kind(), TokenKind::LBracket) {
            return Ok(params);
        }
        let start = self.bump().span;
        while !matches!(self.peek_kind(), TokenKind::RBracket | TokenKind::Eof) {
            let param = self.expect_ident("type parameter name, such as `T`")?;
            if params.iter().any(|p| p.name == param.name) {
                self.error(format!("duplicate type parameter `{}`", param.name), param.span);
            } else {
                params.push(param);
            }
            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }
        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
        if params.is_empty() {
            self.error(
                "write at least one type parameter in the brackets, such as `[T]`",
                start.merge(end),
            );
        }
        Ok(params)
    }

    /// Parses the types in `Stack[int]` or `Pair[int, str]`, from the `[` on.
    fn parse_type_args(&mut self) -> Result<(Vec<TypeExpr>, Span), ()> {
        self.expect(&TokenKind::LBracket, "`[`")?;
        let mut args = vec![self.parse_type()?];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek_kind(), TokenKind::RBracket) {
                break;
            }
            args.push(self.parse_type()?);
        }
        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
        Ok((args, end))
    }

    /// True when the brackets at the `[` ahead can only hold types, because no index has a comma, a
    /// `?` with nothing after it, or a `&&` with no value before it: `Pair[int, str]`, `Stack[int?]`.
    fn at_type_args(&self) -> bool {
        let mut depth = 0usize;
        let mut before = &TokenKind::Comma;
        for token in &self.tokens[self.pos..] {
            let kind = &token.kind;
            let ends_type = matches!(
                kind,
                TokenKind::RBracket
                    | TokenKind::RParen
                    | TokenKind::Comma
                    | TokenKind::Colon
                    | TokenKind::Semicolon
                    | TokenKind::Question
            );
            let starts_type = matches!(
                before,
                TokenKind::LBracket
                    | TokenKind::LParen
                    | TokenKind::Comma
                    | TokenKind::Colon
                    | TokenKind::Amp
                    | TokenKind::Mut
            );
            if matches!(before, TokenKind::Question) && ends_type
                || matches!(kind, TokenKind::AmpAmp) && starts_type
                || matches!(kind, TokenKind::Comma) && depth == 1
            {
                return true;
            }
            match kind {
                TokenKind::LBracket | TokenKind::LParen => depth += 1,
                TokenKind::RBracket | TokenKind::RParen => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return false;
                    }
                }
                TokenKind::LBrace | TokenKind::RBrace | TokenKind::Eof => return false,
                _ => {}
            }
            before = kind;
        }
        false
    }

    fn at_word(&self, offset: usize, word: &str) -> bool {
        matches!(&self.peek_at(offset).kind, TokenKind::Ident(name) if name == word)
    }

    /// True at `self`, `&self` or `&mut self`.
    fn at_self_param(&self) -> bool {
        let offset = match (&self.peek().kind, &self.peek_at(1).kind) {
            (TokenKind::Amp, TokenKind::Mut) => 2,
            (TokenKind::Amp, _) => 1,
            _ => 0,
        };
        self.at_word(offset, "self") && self.peek_at(offset + 1).kind != TokenKind::Colon
    }

    /// Parses `self`, `&self` or `&mut self`, with an optional `from`. Its type is the owner.
    fn parse_self_param(&mut self, owner: Option<Owner<'_>>) -> Result<Param, ()> {
        let start = self.peek().span;
        let reference = self.eat(&TokenKind::Amp);
        let mutable = reference && self.eat(&TokenKind::Mut);
        let name = self.expect_ident("`self`")?;
        let (owner, type_params) = owner.unwrap_or(("self", &[]));
        let kind = if type_params.is_empty() {
            TypeKind::Named(owner.to_string())
        } else {
            let arg = |p: &Ident| TypeExpr {
                kind: TypeKind::Named(p.name.clone()),
                span: name.span,
            };
            TypeKind::Generic {
                name: Ident::new(owner, name.span),
                args: type_params.iter().map(arg).collect(),
            }
        };
        let named = TypeExpr {
            kind,
            span: name.span,
        };
        let span = start.merge(name.span);
        let ty = if reference {
            TypeExpr {
                kind: TypeKind::Ref {
                    mutable,
                    inner: Box::new(named),
                },
                span,
            }
        } else {
            named
        };
        let from = self.parse_from(true)?;
        Ok(Param {
            span: from.last().map_or(span, |f| span.merge(f.span)),
            name,
            ty,
            from,
        })
    }

    /// Parses an optional `from a, p.text`. `from` is only special here, right after a type.
    ///
    /// Among parameters, a name followed by `:` starts the next parameter instead of being
    /// another source: `out: &mut [&str] from a, b: int`.
    fn parse_from(&mut self, in_params: bool) -> Result<Vec<FromPath>, ()> {
        let mut paths = Vec::new();
        if !self.at_word(0, "from") {
            return Ok(paths);
        }
        self.bump();
        loop {
            let param = self.expect_ident("parameter name after `from`")?;
            let mut span = param.span;
            let mut fields = Vec::new();
            while self.eat(&TokenKind::Dot) {
                let field = self.expect_ident("field name")?;
                span = span.merge(field.span);
                fields.push(field);
            }
            paths.push(FromPath {
                param,
                fields,
                span,
            });
            let another = matches!(self.peek_kind(), TokenKind::Comma)
                && (!in_params
                    || matches!(self.peek_at(1).kind, TokenKind::Ident(_))
                        && self.peek_at(2).kind != TokenKind::Colon);
            if !another {
                return Ok(paths);
            }
            self.bump();
        }
    }

    // -------------------------------------------------------------------------
    // Type expressions
    // -------------------------------------------------------------------------

    fn parse_type(&mut self) -> Result<TypeExpr, ()> {
        self.parse_type_inner(true)
    }

    /// Parses a type without allowing a trailing `?` (used after `as` so `x as int ? a : b`
    /// unambiguously parses as a ternary expression).
    fn parse_type_no_optional(&mut self) -> Result<TypeExpr, ()> {
        self.parse_type_inner(false)
    }

    fn parse_type_inner(&mut self, allow_optional: bool) -> Result<TypeExpr, ()> {
        let mut ty = self.parse_type_non_optional()?;
        if allow_optional {
            while let TokenKind::Question = self.peek_kind() {
                let q = self.bump();
                let span = ty.span.merge(q.span);
                ty = TypeExpr {
                    kind: TypeKind::Optional(Box::new(ty)),
                    span,
                };
            }
        }
        Ok(ty)
    }

    fn parse_type_non_optional(&mut self) -> Result<TypeExpr, ()> {
        self.enter_depth()?;
        let res = match self.peek_kind().clone() {
            TokenKind::AmpAmp => {
                let start = self.bump().span;
                let mutable = self.eat(&TokenKind::Mut);
                let inner = self.parse_type_non_optional();
                inner.map(|inner| {
                    let span = start.merge(inner.span);
                    let first = TypeExpr {
                        kind: TypeKind::Ref {
                            mutable,
                            inner: Box::new(inner),
                        },
                        span,
                    };
                    TypeExpr {
                        kind: TypeKind::Ref {
                            mutable: false,
                            inner: Box::new(first),
                        },
                        span,
                    }
                })
            }
            TokenKind::Amp => {
                let start = self.bump().span;
                let mutable = self.eat(&TokenKind::Mut);
                let inner = self.parse_type_non_optional();
                inner.map(|inner| {
                    let span = start.merge(inner.span);
                    TypeExpr {
                        kind: TypeKind::Ref {
                            mutable,
                            inner: Box::new(inner),
                        },
                        span,
                    }
                })
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                self.parse_type().and_then(|inner| {
                    let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                    Ok(TypeExpr {
                        kind: inner.kind,
                        span: start.merge(end),
                    })
                })
            }
            TokenKind::LBracket => {
                let start = self.bump().span;
                self.parse_type().and_then(|first| {
                    if self.eat(&TokenKind::Colon) {
                        let val = self.parse_type()?;
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        Ok(TypeExpr {
                            kind: TypeKind::Map(Box::new(first), Box::new(val)),
                            span: start.merge(end),
                        })
                    } else if self.eat(&TokenKind::Semicolon) {
                        let len = self.parse_array_len()?;
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        Ok(TypeExpr {
                            kind: TypeKind::Array {
                                elem: Box::new(first),
                                len,
                            },
                            span: start.merge(end),
                        })
                    } else {
                        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                        Ok(TypeExpr {
                            kind: TypeKind::List(Box::new(first)),
                            span: start.merge(end),
                        })
                    }
                })
            }
            TokenKind::Ident(name) => {
                let span = self.bump().span;
                if matches!(self.peek_kind(), TokenKind::LBracket) {
                    self.parse_type_args().map(|(args, end)| TypeExpr {
                        kind: TypeKind::Generic {
                            name: Ident::new(name, span),
                            args,
                        },
                        span: span.merge(end),
                    })
                } else {
                    Ok(TypeExpr {
                        kind: TypeKind::Named(name),
                        span,
                    })
                }
            }
            other => {
                let span = self.peek().span;
                self.error(format!("expected type, found {}", other.describe()), span);
                Err(())
            }
        };
        self.depth -= 1;
        res
    }

    fn parse_array_len(&mut self) -> Result<usize, ()> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int { value, suffix } => {
                self.bump();
                if let Some(suf) = suffix
                    && suf != IntSuffix::Usize
                {
                    self.error(
                        "array length must be an unsuffixed or `usize` integer literal",
                        tok.span,
                    );
                    return Ok(0);
                }
                if value > MAX_ARRAY_LEN as u128 {
                    self.error(
                        format!(
                            "array length `{value}` exceeds maximum supported fixed array size ({MAX_ARRAY_LEN})"
                        ),
                        tok.span,
                    );
                    return Ok(0);
                }
                Ok(value as usize)
            }
            other => {
                self.error(
                    format!(
                        "expected non-negative integer literal for array length, found {}",
                        other.describe()
                    ),
                    tok.span,
                );
                Err(())
            }
        }
    }

    // -------------------------------------------------------------------------
    // Blocks and statements
    // -------------------------------------------------------------------------

    fn parse_block(&mut self) -> Result<Block, ()> {
        self.enter_depth()?;
        let res = (|| {
            let start = self.expect(&TokenKind::LBrace, "`{`")?.span;
            self.skip_separators();

            let mut stmts = Vec::new();
            while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
                && !self.depth_exceeded
            {
                let before = self.pos;
                match self.parse_stmt() {
                    Ok(stmt) => stmts.push(stmt),
                    Err(()) => {
                        if self.depth_exceeded {
                            break;
                        }
                        self.sync_stmt();
                        if self.pos == before
                            && !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
                        {
                            self.bump();
                        }
                    }
                }
                self.skip_separators();
            }

            if self.depth_exceeded {
                return Err(());
            }

            let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
            Ok(Block {
                stmts,
                span: start.merge(end),
            })
        })();
        self.depth -= 1;
        res
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ()> {
        let stmt = match self.peek_kind() {
            TokenKind::Let => self.parse_let_stmt()?,
            TokenKind::Return => self.parse_return_stmt()?,
            TokenKind::Fail => self.parse_fail_stmt()?,
            TokenKind::Break => {
                let span = self.bump().span;
                Stmt {
                    kind: StmtKind::Break,
                    span,
                }
            }
            TokenKind::Continue => {
                let span = self.bump().span;
                Stmt {
                    kind: StmtKind::Continue,
                    span,
                }
            }
            TokenKind::While => self.parse_while_stmt()?,
            TokenKind::For => self.parse_for_stmt()?,
            _ => {
                let expr = self.parse_expr()?;
                if let Some(op) = self.peek_assign_op() {
                    if !is_assignable_place(&expr) {
                        self.error("invalid assignment target", expr.span);
                    }
                    self.bump();
                    self.skip_newlines();
                    let value = self.parse_expr()?;
                    let span = expr.span.merge(value.span);
                    Stmt {
                        kind: StmtKind::Assign {
                            target: expr,
                            op,
                            value,
                        },
                        span,
                    }
                } else {
                    let span = expr.span;
                    let has_semi = self.eat(&TokenKind::Semicolon);
                    return self.finish_stmt(
                        Stmt {
                            kind: StmtKind::Expr { expr, has_semi },
                            span,
                        },
                        has_semi,
                    );
                }
            }
        };

        let has_semi = self.eat(&TokenKind::Semicolon);
        self.finish_stmt(stmt, has_semi)
    }

    fn finish_stmt(&mut self, stmt: Stmt, already_saw_semi: bool) -> Result<Stmt, ()> {
        if already_saw_semi {
            return Ok(stmt);
        }
        let ended_with_block = match &stmt.kind {
            StmtKind::While { .. } | StmtKind::For { .. } => true,
            StmtKind::Expr { expr, .. } => matches!(
                expr.kind,
                ExprKind::If { .. }
                    | ExprKind::When { .. }
                    | ExprKind::ElseBlock { .. }
                    | ExprKind::Block(_)
            ),
            StmtKind::Let { value, .. } => matches!(value.kind, ExprKind::ElseBlock { .. }),
            _ => false,
        };

        if ended_with_block
            || matches!(
                self.peek_kind(),
                TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
            )
        {
            Ok(stmt)
        } else {
            let tok = self.peek().clone();
            self.error(
                format!(
                    "expected newline or `;` after statement, found {}",
                    tok.kind.describe()
                ),
                tok.span,
            );
            Err(())
        }
    }

    fn parse_let_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Let, "`let`")?.span;
        let mutable = self.eat(&TokenKind::Mut);
        let name = self.expect_ident("variable name")?;
        let ty = if self.eat(&TokenKind::Colon) {
            Some(self.parse_type()?)
        } else {
            None
        };
        self.expect(&TokenKind::Eq, "`=`")?;
        self.skip_newlines();
        let value = self.parse_expr()?;
        let span = start.merge(value.span);
        Ok(Stmt {
            kind: StmtKind::Let {
                mutable,
                name,
                ty,
                value,
            },
            span,
        })
    }

    fn parse_return_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Return, "`return`")?.span;
        if matches!(
            self.peek_kind(),
            TokenKind::Newline | TokenKind::Semicolon | TokenKind::RBrace | TokenKind::Eof
        ) {
            Ok(Stmt {
                kind: StmtKind::Return(None),
                span: start,
            })
        } else {
            let expr = self.parse_expr()?;
            let span = start.merge(expr.span);
            Ok(Stmt {
                kind: StmtKind::Return(Some(expr)),
                span,
            })
        }
    }

    fn parse_fail_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::Fail, "`fail`")?.span;
        let expr = self.parse_expr()?;
        let span = start.merge(expr.span);
        Ok(Stmt {
            kind: StmtKind::Fail(expr),
            span,
        })
    }

    fn parse_while_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::While, "`while`")?.span;
        let cond = self.parse_cond_expr()?;
        self.skip_newlines();
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(Stmt {
            kind: StmtKind::While { cond, body },
            span,
        })
    }

    fn parse_for_stmt(&mut self) -> Result<Stmt, ()> {
        let start = self.expect(&TokenKind::For, "`for`")?.span;
        let binding = self.expect_ident("loop variable name")?;
        self.expect(&TokenKind::In, "`in`")?;
        let iter = self.parse_cond_expr()?;
        self.skip_newlines();
        let body = self.parse_block()?;
        let span = start.merge(body.span);
        Ok(Stmt {
            kind: StmtKind::For {
                binding,
                iter,
                body,
            },
            span,
        })
    }

    fn peek_assign_op(&self) -> Option<AssignOp> {
        match self.peek_kind() {
            TokenKind::Eq => Some(AssignOp::Assign),
            TokenKind::PlusEq => Some(AssignOp::AddAssign),
            TokenKind::MinusEq => Some(AssignOp::SubAssign),
            TokenKind::StarEq => Some(AssignOp::MulAssign),
            TokenKind::SlashEq => Some(AssignOp::DivAssign),
            TokenKind::PercentEq => Some(AssignOp::RemAssign),
            TokenKind::AmpEq => Some(AssignOp::BitAndAssign),
            TokenKind::PipeEq => Some(AssignOp::BitOrAssign),
            TokenKind::CaretEq => Some(AssignOp::BitXorAssign),
            TokenKind::LtLtEq => Some(AssignOp::ShlAssign),
            TokenKind::GtGtEq => Some(AssignOp::ShrAssign),
            _ => None,
        }
    }

    // -------------------------------------------------------------------------
    // Expressions (Pratt parser)
    // -------------------------------------------------------------------------

    fn parse_expr(&mut self) -> Result<Expr, ()> {
        self.parse_expr_bp(0, true)
    }

    /// Parses an expression before a `{ ... }` header (`if`, `while`, `for`, `when`),
    /// disabling bare `else { ... }` / `else ident { ... }` so `{` stays with the outer header.
    fn parse_cond_expr(&mut self) -> Result<Expr, ()> {
        self.parse_expr_bp(0, false)
    }

    fn parse_expr_bp(&mut self, min_bp: u8, allow_else_block: bool) -> Result<Expr, ()> {
        self.enter_depth()?;
        let res = self.parse_expr_bp_inner(min_bp, allow_else_block);
        self.depth -= 1;
        res
    }

    fn parse_expr_bp_inner(&mut self, min_bp: u8, allow_else_block: bool) -> Result<Expr, ()> {
        let mut lhs = self.parse_prefix(allow_else_block)?;

        loop {
            // Postfix operators (`(`, `.`, `[`) — bp = 35
            match self.peek_kind() {
                TokenKind::LParen if 35 >= min_bp => {
                    lhs = self.parse_call(lhs)?;
                    continue;
                }
                TokenKind::Dot if 35 >= min_bp => {
                    self.bump();
                    let field = self.expect_ident("field or method name")?;
                    let span = lhs.span.merge(field.span);
                    lhs = Expr {
                        kind: ExprKind::Field {
                            object: Box::new(lhs),
                            field,
                        },
                        span,
                    };
                    continue;
                }
                TokenKind::Newline
                    if 35 >= min_bp && matches!(self.peek_at(1).kind, TokenKind::Dot) =>
                {
                    self.bump(); // consume Newline
                    self.bump(); // consume Dot
                    let field = self.expect_ident("field or method name")?;
                    let span = lhs.span.merge(field.span);
                    lhs = Expr {
                        kind: ExprKind::Field {
                            object: Box::new(lhs),
                            field,
                        },
                        span,
                    };
                    continue;
                }
                TokenKind::LBracket if 35 >= min_bp => {
                    if matches!(lhs.kind, ExprKind::Ident(_) | ExprKind::Field { .. })
                        && self.at_type_args()
                    {
                        let (args, end) = self.parse_type_args()?;
                        let span = lhs.span.merge(end);
                        lhs = Expr {
                            kind: ExprKind::TypeArgs {
                                object: Box::new(lhs),
                                args,
                            },
                            span,
                        };
                        continue;
                    }
                    self.bump();
                    let index = self.parse_expr()?;
                    let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
                    let span = lhs.span.merge(end);
                    lhs = Expr {
                        kind: ExprKind::Index {
                            object: Box::new(lhs),
                            index: Box::new(index),
                        },
                        span,
                    };
                    continue;
                }
                _ => {}
            }

            // Cast `as Type` (no trailing `?`) — bp = 27
            if matches!(self.peek_kind(), TokenKind::As) && 27 >= min_bp {
                self.bump();
                let ty = self.parse_type_no_optional()?;
                let span = lhs.span.merge(ty.span);
                lhs = Expr {
                    kind: ExprKind::Cast {
                        expr: Box::new(lhs),
                        ty,
                    },
                    span,
                };
                continue;
            }

            // Binary infix operators
            if let Some((op, l_bp, r_bp)) = self.peek_infix_binary() {
                if l_bp < min_bp {
                    break;
                }
                self.bump();
                self.skip_newlines();
                let rhs = self.parse_expr_bp(r_bp, allow_else_block)?;
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Binary {
                        left: Box::new(lhs),
                        op,
                        right: Box::new(rhs),
                    },
                    span,
                };
                continue;
            }

            // Range `a..b` — bp = 7..8
            if matches!(self.peek_kind(), TokenKind::DotDot) {
                if 7 < min_bp {
                    break;
                }
                self.bump();
                self.skip_newlines();
                let rhs = self.parse_expr_bp(8, allow_else_block)?;
                let span = lhs.span.merge(rhs.span);
                lhs = Expr {
                    kind: ExprKind::Range {
                        start: Box::new(lhs),
                        end: Box::new(rhs),
                    },
                    span,
                };
                continue;
            }

            // Ternary `cond ? then_expr : else_expr` (right-associative) — bp = 5..5
            if matches!(self.peek_kind(), TokenKind::Question) {
                if 5 < min_bp {
                    break;
                }
                lhs = self.parse_ternary_tail(lhs, allow_else_block)?;
                continue;
            }

            // Optional / error handler `expr else ...` — bp = 3..3
            if matches!(self.peek_kind(), TokenKind::Else) {
                if 3 < min_bp {
                    break;
                }
                lhs = self.parse_else_tail(lhs, allow_else_block)?;
                continue;
            }

            break;
        }

        Ok(lhs)
    }

    fn parse_ternary_tail(&mut self, lhs: Expr, allow_else_block: bool) -> Result<Expr, ()> {
        self.bump(); // `?`
        self.skip_newlines();
        let then_expr = self.parse_expr()?;
        self.skip_newlines();
        self.expect(&TokenKind::Colon, "`:` in ternary expression")?;
        self.skip_newlines();
        let else_expr = self.parse_expr_bp(5, allow_else_block)?;
        let span = lhs.span.merge(else_expr.span);
        Ok(Expr {
            kind: ExprKind::Ternary {
                cond: Box::new(lhs),
                then_expr: Box::new(then_expr),
                else_expr: Box::new(else_expr),
            },
            span,
        })
    }

    fn parse_else_tail(&mut self, lhs: Expr, allow_else_block: bool) -> Result<Expr, ()> {
        self.bump(); // `else`
        if allow_else_block && matches!(self.peek_kind(), TokenKind::LBrace) {
            let block = self.parse_block()?;
            let span = lhs.span.merge(block.span);
            Ok(Expr {
                kind: ExprKind::ElseBlock {
                    expr: Box::new(lhs),
                    binding: None,
                    block,
                },
                span,
            })
        } else if allow_else_block
            && matches!(self.peek_kind(), TokenKind::Ident(_))
            && matches!(self.peek_at(1).kind, TokenKind::LBrace)
        {
            let binding = self.expect_ident("error binding name")?;
            let block = self.parse_block()?;
            let span = lhs.span.merge(block.span);
            Ok(Expr {
                kind: ExprKind::ElseBlock {
                    expr: Box::new(lhs),
                    binding: Some(binding),
                    block,
                },
                span,
            })
        } else {
            let fallback = self.parse_expr_bp(3, allow_else_block)?;
            let span = lhs.span.merge(fallback.span);
            Ok(Expr {
                kind: ExprKind::ElseValue {
                    expr: Box::new(lhs),
                    fallback: Box::new(fallback),
                },
                span,
            })
        }
    }

    fn peek_infix_binary(&self) -> Option<(BinaryOp, u8, u8)> {
        match self.peek_kind() {
            TokenKind::PipePipe => Some((BinaryOp::Or, 9, 10)),
            TokenKind::AmpAmp => Some((BinaryOp::And, 11, 12)),
            TokenKind::EqEq => Some((BinaryOp::Eq, 13, 14)),
            TokenKind::BangEq => Some((BinaryOp::NotEq, 13, 14)),
            TokenKind::Lt => Some((BinaryOp::Lt, 13, 14)),
            TokenKind::LtEq => Some((BinaryOp::LtEq, 13, 14)),
            TokenKind::Gt => Some((BinaryOp::Gt, 13, 14)),
            TokenKind::GtEq => Some((BinaryOp::GtEq, 13, 14)),
            TokenKind::Pipe => Some((BinaryOp::BitOr, 15, 16)),
            TokenKind::Caret => Some((BinaryOp::BitXor, 17, 18)),
            TokenKind::Amp => Some((BinaryOp::BitAnd, 19, 20)),
            TokenKind::LtLt => Some((BinaryOp::Shl, 21, 22)),
            TokenKind::GtGt => Some((BinaryOp::Shr, 21, 22)),
            TokenKind::Plus => Some((BinaryOp::Add, 23, 24)),
            TokenKind::Minus => Some((BinaryOp::Sub, 23, 24)),
            TokenKind::Star => Some((BinaryOp::Mul, 25, 26)),
            TokenKind::Slash => Some((BinaryOp::Div, 25, 26)),
            TokenKind::Percent => Some((BinaryOp::Rem, 25, 26)),
            _ => None,
        }
    }

    fn parse_prefix(&mut self, allow_else_block: bool) -> Result<Expr, ()> {
        match self.peek_kind() {
            // `try expr` — bp = 29 (tighter than binary/else)
            TokenKind::Try => {
                let start = self.bump().span;
                let inner = self.parse_expr_bp(29, allow_else_block)?;
                let span = start.merge(inner.span);
                Ok(Expr {
                    kind: ExprKind::Try(Box::new(inner)),
                    span,
                })
            }
            // Prefix unary operators — bp = 29
            TokenKind::Minus | TokenKind::Bang | TokenKind::Tilde | TokenKind::Star | TokenKind::Amp => {
                self.parse_unary(allow_else_block)
            }
            TokenKind::LParen => {
                let start = self.bump().span;
                let mut expr = self.parse_expr()?;
                let end = self.expect(&TokenKind::RParen, "`)`")?.span;
                expr.span = start.merge(end);
                Ok(expr)
            }
            TokenKind::LBracket => self.parse_list_or_map(),
            TokenKind::If => self.parse_if_expr(),
            TokenKind::When => self.parse_when_expr(),
            TokenKind::LBrace => {
                let block = self.parse_block()?;
                let span = block.span;
                Ok(Expr {
                    kind: ExprKind::Block(block),
                    span,
                })
            }
            _ => self.parse_atom(),
        }
    }

    fn parse_unary(&mut self, allow_else_block: bool) -> Result<Expr, ()> {
        let tok = self.bump();
        let start = tok.span;
        let op = match tok.kind {
            TokenKind::Minus => UnaryOp::Neg,
            TokenKind::Bang => UnaryOp::Not,
            TokenKind::Tilde => UnaryOp::BitNot,
            TokenKind::Star => UnaryOp::Deref,
            TokenKind::Amp => {
                if self.eat(&TokenKind::Mut) {
                    UnaryOp::RefMut
                } else {
                    UnaryOp::Ref
                }
            }
            _ => unreachable!(),
        };
        let expr = self.parse_expr_bp(29, allow_else_block)?;
        let span = start.merge(expr.span);
        Ok(Expr {
            kind: ExprKind::Unary {
                op,
                expr: Box::new(expr),
            },
            span,
        })
    }

    fn parse_atom(&mut self) -> Result<Expr, ()> {
        let tok = self.peek().clone();
        match tok.kind {
            TokenKind::Int { value, suffix } => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Int { value, suffix }),
                    span: tok.span,
                })
            }
            TokenKind::Float { value, suffix } => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Float { value, suffix }),
                    span: tok.span,
                })
            }
            TokenKind::Char(c) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Char(c)),
                    span: tok.span,
                })
            }
            TokenKind::Str(s) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Str(s)),
                    span: tok.span,
                })
            }
            TokenKind::True => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Bool(true)),
                    span: tok.span,
                })
            }
            TokenKind::False => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::Bool(false)),
                    span: tok.span,
                })
            }
            TokenKind::None => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Literal(Literal::None),
                    span: tok.span,
                })
            }
            TokenKind::Ident(name) => {
                self.bump();
                Ok(Expr {
                    kind: ExprKind::Ident(name),
                    span: tok.span,
                })
            }
            other => {
                self.error(
                    format!("expected expression, found {}", other.describe()),
                    tok.span,
                );
                Err(())
            }
        }
    }

    fn parse_call(&mut self, callee: Expr) -> Result<Expr, ()> {
        self.expect(&TokenKind::LParen, "`(`")?;
        let mut args = Vec::new();

        while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
            let arg = if matches!(self.peek_kind(), TokenKind::Ident(_))
                && matches!(self.peek_at(1).kind, TokenKind::Colon)
            {
                let name = self.expect_ident("argument name")?;
                self.expect(&TokenKind::Colon, "`:`")?;
                let value = self.parse_expr()?;
                let span = name.span.merge(value.span);
                CallArg {
                    name: Some(name),
                    value,
                    span,
                }
            } else {
                let value = self.parse_expr()?;
                let span = value.span;
                CallArg {
                    name: None,
                    value,
                    span,
                }
            };
            args.push(arg);

            if !self.eat(&TokenKind::Comma) {
                break;
            }
        }

        let end = self.expect(&TokenKind::RParen, "`)`")?.span;
        let span = callee.span.merge(end);
        Ok(Expr {
            kind: ExprKind::Call {
                callee: Box::new(callee),
                args,
            },
            span,
        })
    }

    fn parse_list_or_map(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::LBracket, "`[`")?.span;

        // Empty list `[]`
        if self.eat(&TokenKind::RBracket) {
            return Ok(Expr {
                kind: ExprKind::List(Vec::new()),
                span: start.merge(self.prev_span()),
            });
        }

        // Empty map `[:]`
        if self.eat(&TokenKind::Colon) {
            let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            return Ok(Expr {
                kind: ExprKind::Map(Vec::new()),
                span: start.merge(end),
            });
        }

        let first = self.parse_expr()?;

        // Map literal `[k: v, ...]`
        if self.eat(&TokenKind::Colon) {
            let first_val = self.parse_expr()?;
            let mut entries = vec![(first, first_val)];

            while self.eat(&TokenKind::Comma) {
                if matches!(self.peek_kind(), TokenKind::RBracket) {
                    break;
                }
                let k = self.parse_expr()?;
                self.expect(&TokenKind::Colon, "`:` in map literal")?;
                let v = self.parse_expr()?;
                entries.push((k, v));
            }

            let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            return Ok(Expr {
                kind: ExprKind::Map(entries),
                span: start.merge(end),
            });
        }

        // Fixed-size array repeat literal `[val; N]`
        if self.eat(&TokenKind::Semicolon) {
            let len = self.parse_array_len()?;
            let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
            return Ok(Expr {
                kind: ExprKind::ArrayRepeat {
                    value: Box::new(first),
                    len,
                },
                span: start.merge(end),
            });
        }

        // List literal `[a, b, ...]`
        let mut elems = vec![first];
        while self.eat(&TokenKind::Comma) {
            if matches!(self.peek_kind(), TokenKind::RBracket) {
                break;
            }
            elems.push(self.parse_expr()?);
        }

        let end = self.expect(&TokenKind::RBracket, "`]`")?.span;
        Ok(Expr {
            kind: ExprKind::List(elems),
            span: start.merge(end),
        })
    }

    fn parse_if_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::If, "`if`")?.span;
        let cond = self.parse_cond_expr()?;
        self.skip_newlines();
        let then_branch = self.parse_block()?;
        let mut end = then_branch.span;

        // Allow `else` on the same line or the next line after `}`.
        let has_else = if matches!(self.peek_kind(), TokenKind::Else) {
            true
        } else if matches!(self.peek_kind(), TokenKind::Newline)
            && matches!(self.peek_at(1).kind, TokenKind::Else)
        {
            self.bump();
            true
        } else {
            false
        };

        let else_branch = if has_else {
            self.bump(); // consume `else`
            self.skip_newlines();
            if matches!(self.peek_kind(), TokenKind::If) {
                let nested = self.parse_if_expr()?;
                end = nested.span;
                Some(Box::new(ElseBranch::If(nested)))
            } else {
                let block = self.parse_block()?;
                end = block.span;
                Some(Box::new(ElseBranch::Block(block)))
            }
        } else {
            None
        };

        Ok(Expr {
            kind: ExprKind::If {
                cond: Box::new(cond),
                then_branch,
                else_branch,
            },
            span: start.merge(end),
        })
    }

    fn parse_when_expr(&mut self) -> Result<Expr, ()> {
        let start = self.expect(&TokenKind::When, "`when`")?.span;
        let scrutinee = self.parse_cond_expr()?;
        self.skip_newlines();
        self.expect(&TokenKind::LBrace, "`{`")?;
        self.skip_separators();

        let mut arms = Vec::new();
        while !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
            && !self.depth_exceeded
        {
            let before = self.pos;
            match self.parse_when_arm() {
                Ok(arm) => arms.push(arm),
                Err(()) => {
                    if self.depth_exceeded {
                        break;
                    }
                    self.sync_stmt();
                    if self.pos == before
                        && !matches!(self.peek_kind(), TokenKind::RBrace | TokenKind::Eof)
                    {
                        self.bump();
                    }
                }
            }
            self.skip_separators();
        }

        if self.depth_exceeded {
            return Err(());
        }

        let end = self.expect(&TokenKind::RBrace, "`}`")?.span;
        Ok(Expr {
            kind: ExprKind::When {
                scrutinee: Box::new(scrutinee),
                arms,
            },
            span: start.merge(end),
        })
    }

    fn parse_when_arm(&mut self) -> Result<WhenArm, ()> {
        let pattern = self.parse_pattern()?;
        let pat_span = pattern_span(&pattern);
        self.skip_newlines();
        let body = self.parse_block()?;
        let arm_span = pat_span.merge(body.span);
        Ok(WhenArm {
            pattern,
            body,
            span: arm_span,
        })
    }

    fn parse_pattern(&mut self) -> Result<Pattern, ()> {
        match self.peek_kind().clone() {
            TokenKind::Ident(s) if s == "_" => {
                let span = self.bump().span;
                Ok(Pattern::Wildcard(span))
            }
            TokenKind::Ident(_) => {
                let first = self.expect_ident("pattern name")?;
                let (qualifier, name) = if self.eat(&TokenKind::Dot) {
                    let variant = self.expect_ident("variant name")?;
                    (Some(first), variant)
                } else {
                    (None, first)
                };

                let mut bindings = Vec::new();
                let mut end = name.span;
                if self.eat(&TokenKind::LParen) {
                    while !matches!(self.peek_kind(), TokenKind::RParen | TokenKind::Eof) {
                        bindings.push(self.expect_ident("pattern binding")?);
                        if !self.eat(&TokenKind::Comma) {
                            break;
                        }
                    }
                    end = self.expect(&TokenKind::RParen, "`)`")?.span;
                }

                let start = qualifier.as_ref().map_or(name.span, |q| q.span);
                Ok(Pattern::Variant {
                    qualifier,
                    name,
                    bindings,
                    span: start.merge(end),
                })
            }
            TokenKind::Minus => {
                let minus_span = self.bump().span;
                match self.peek_kind().clone() {
                    TokenKind::Int { value, suffix } => {
                        let lit_span = self.bump().span;
                        Ok(Pattern::Literal {
                            neg: true,
                            lit: Literal::Int { value, suffix },
                            span: minus_span.merge(lit_span),
                        })
                    }
                    TokenKind::Float { value, suffix } => {
                        let lit_span = self.bump().span;
                        Ok(Pattern::Literal {
                            neg: true,
                            lit: Literal::Float { value, suffix },
                            span: minus_span.merge(lit_span),
                        })
                    }
                    other => {
                        let span = self.peek().span;
                        self.error(
                            format!(
                                "expected integer or float literal after `-` in pattern, found {}",
                                other.describe()
                            ),
                            span,
                        );
                        Err(())
                    }
                }
            }
            TokenKind::Int { value, suffix } => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Int { value, suffix },
                    span,
                })
            }
            TokenKind::Float { value, suffix } => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Float { value, suffix },
                    span,
                })
            }
            TokenKind::Char(c) => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Char(c),
                    span,
                })
            }
            TokenKind::Str(s) => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Str(s),
                    span,
                })
            }
            TokenKind::True => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Bool(true),
                    span,
                })
            }
            TokenKind::False => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::Bool(false),
                    span,
                })
            }
            TokenKind::None => {
                let span = self.bump().span;
                Ok(Pattern::Literal {
                    neg: false,
                    lit: Literal::None,
                    span,
                })
            }
            other => {
                let span = self.peek().span;
                self.error(
                    format!(
                        "expected pattern in `when` arm, found {}",
                        other.describe()
                    ),
                    span,
                );
                Err(())
            }
        }
    }
}

fn is_assignable_place(expr: &Expr) -> bool {
    matches!(
        expr.kind,
        ExprKind::Ident(_)
            | ExprKind::Field { .. }
            | ExprKind::Index { .. }
            | ExprKind::Unary {
                op: UnaryOp::Deref,
                ..
            }
    )
}

fn pattern_span(pat: &Pattern) -> Span {
    match pat {
        Pattern::Wildcard(s)
        | Pattern::Literal { span: s, .. }
        | Pattern::Variant { span: s, .. } => *s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer;

    fn parse_src(src: &str) -> Program {
        let tokens = lexer::lex(src).expect("lex should succeed");
        parse(&tokens).expect("parse should succeed")
    }

    fn parse_single_expr(expr_src: &str) -> Expr {
        let src = format!("fn f() {{\n    {expr_src}\n}}\n");
        let prog = parse_src(&src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        let StmtKind::Expr { expr, .. } = &f.body.stmts[0].kind else {
            panic!("expected expr stmt, got {:?}", f.body.stmts[0].kind);
        };
        expr.clone()
    }

    #[test]
    fn parses_type_precedence_and_optional_parens() {
        let src = r#"
struct Types {
    a: User?
    b: &Node?
    c: &mut Node?
    d: &(Node?)
    e: [&str: &mut Node?]
}
"#;
        let prog = parse_src(src);
        let Item::Struct(s) = &prog.items[0] else {
            panic!("expected struct");
        };
        assert_eq!(s.fields.len(), 5);

        // b: &Node? => Optional(Ref(false, Node))
        assert!(matches!(
            &s.fields[1].ty.kind,
            TypeKind::Optional(inner) if matches!(inner.kind, TypeKind::Ref { mutable: false, .. })
        ));
        // c: &mut Node? => Optional(Ref(true, Node))
        assert!(matches!(
            &s.fields[2].ty.kind,
            TypeKind::Optional(inner) if matches!(inner.kind, TypeKind::Ref { mutable: true, .. })
        ));
        // d: &(Node?) => Ref(false, Optional(Node))
        assert!(matches!(
            &s.fields[3].ty.kind,
            TypeKind::Ref { mutable: false, inner } if matches!(inner.kind, TypeKind::Optional(_))
        ));
        // e: [&str: &mut Node?] => Map(Ref(str), Optional(Ref(mut Node)))
        assert!(matches!(&s.fields[4].ty.kind, TypeKind::Map(_, _)));
    }

    #[test]
    fn cast_before_ternary_does_not_steal_question_mark() {
        let expr = parse_single_expr("x as int ? a : b");
        let ExprKind::Ternary {
            cond,
            then_expr,
            else_expr,
        } = expr.kind
        else {
            panic!("expected ternary, got {:?}", expr.kind);
        };
        assert!(matches!(
            cond.kind,
            ExprKind::Cast {
                ty: TypeExpr {
                    kind: TypeKind::Named(ref n),
                    ..
                },
                ..
            } if n == "int"
        ));
        assert!(matches!(then_expr.kind, ExprKind::Ident(ref s) if s == "a"));
        assert!(matches!(else_expr.kind, ExprKind::Ident(ref s) if s == "b"));
    }

    #[test]
    fn ternary_is_right_associative() {
        let expr = parse_single_expr("a ? 1 : b ? 2 : 3");
        let ExprKind::Ternary { else_expr, .. } = expr.kind else {
            panic!("expected outer ternary");
        };
        assert!(matches!(else_expr.kind, ExprKind::Ternary { .. }));
    }

    #[test]
    fn precedence_of_try_and_else() {
        // `try find_user(1) else default_user` -> ElseValue(Try(...), default_user)
        let e3 = parse_single_expr("try find_user(1) else default_user");
        assert!(matches!(
            e3.kind,
            ExprKind::ElseValue { ref expr, .. } if matches!(expr.kind, ExprKind::Try(_))
        ));
    }

    #[test]
    fn optional_semicolons_and_multi_stmt_lines() {
        let src = r#"
fn main() {
    let a = 1; let mut b = 2; b += a;
    let c = if b > 2 { 10 } else { 20 };
    print(c);
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 5);
    }

    #[test]
    fn cond_else_does_not_steal_if_brace() {
        let src = r#"
fn check(flag: bool?) {
    if flag else false {
        print("yes")
    }
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        let StmtKind::Expr { expr, .. } = &f.body.stmts[0].kind else {
            panic!("expected if expr");
        };
        let ExprKind::If {
            cond, then_branch, ..
        } = &expr.kind
        else {
            panic!("expected if");
        };
        assert!(matches!(cond.kind, ExprKind::ElseValue { .. }));
        assert_eq!(then_branch.stmts.len(), 1);
    }

    #[test]
    fn parses_lists_maps_ranges_unary_and_when() {
        let src = r#"
enum Mode {
    Fast
    Custom(level: u8)
}

fn demo(m: &Mode, p: &mut int) -> int fails &str {
    let empty_list: [int] = []
    let empty_map: [&str: int] = [:]
    let ages = ["alice": 30, "bob": 25]
    *p = ~(*p) & 0xFF
    for i in 0..10 {
        if i == 5 { break }
    }
    when m {
        Mode.Fast { return 1 }
        Custom(lvl) { return lvl as int }
        _ { fail "unreachable" }
    }
}
"#;
        let prog = parse_src(src);
        assert_eq!(prog.items.len(), 2);
        let Item::Fn(f) = &prog.items[1] else {
            panic!("expected fn");
        };
        assert!(f.return_type.is_some());
        assert!(f.error_type.is_some());
        assert_eq!(f.body.stmts.len(), 6);
    }

    #[test]
    fn parses_else_blocks() {
        let src = r#"
fn build() -> [int] {
    let kept: [int] = [1, 2, 3]
    let second = next else { return kept }
    let val = work() else err {
        print(err)
        return kept
    }
    return []
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 4);
    }

    #[test]
    fn recovers_and_reports_syntax_errors() {
        let src = r#"
struct Bad {
    x int
}

fn ok() {
    let = 5
    let y = 1 +
}
"#;
        let tokens = lexer::lex(src).expect("lex ok");
        let errs = parse(&tokens).expect_err("expected parse errors");
        assert!(errs.len() >= 2, "expected multiple recovered errors, got {errs:?}");
    }

    #[test]
    fn showcase_example_parses_cleanly() {
        let src = include_str!("../examples/showcase.kr");
        let tokens = lexer::lex(src).expect("showcase lex ok");
        let prog = parse(&tokens).expect("showcase parse ok");
        // 3 structs + 1 enum + 6 fns = 10 top-level items
        assert_eq!(prog.items.len(), 10);
        let tree = prog.format_tree();
        assert!(tree.contains("Fn parse_users"));
        assert!(tree.contains("Ternary(?:)"));
    }

    #[test]
    fn bad_top_level_block_does_not_infinite_loop() {
        // Bare top-level `foo {`
        let tokens = lexer::lex("foo {\n  let x = 1\n}\nfn ok() {}\n").unwrap();
        let (prog, errs) = parse_with_recovery(&tokens);
        assert!(!errs.is_empty());
        assert!(
            prog.items
                .iter()
                .any(|i| matches!(i, Item::Fn(f) if f.name.name == "ok")),
            "expected recovery to parse `fn ok`, got {prog:?}"
        );

        // Broken fn header followed by a block inside its body
        let tokens2 = lexer::lex("fn main( {\n  {\n    let x = 1\n  }\n}\nfn after() {}\n")
            .unwrap();
        let (prog2, errs2) = parse_with_recovery(&tokens2);
        assert!(!errs2.is_empty());
        assert!(
            prog2
                .items
                .iter()
                .any(|i| matches!(i, Item::Fn(f) if f.name.name == "after")),
            "expected recovery to parse `fn after`, got {prog2:?}"
        );
    }

    #[test]
    fn blocks_inside_parens_parse_multi_statement_bodies() {
        let src = r#"
fn demo(a: bool) {
    print(if a {
        foo()
        bar()
    } else {
        baz()
        qux()
    })
    g(h() else {
        log()
        return
    })
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 2);
    }

    #[test]
    fn error_messages_use_readable_token_descriptions() {
        let tokens = lexer::lex("struct Bad {\n  struct: int\n}\n").unwrap();
        let errs = parse(&tokens).unwrap_err();
        assert!(errs[0].message.contains("found `struct`"), "got: {}", errs[0].message);
        assert!(!errs[0].message.contains("kw("), "got: {}", errs[0].message);

        let tokens2 = lexer::lex("fn f() {\n  let x =\n}\n").unwrap();
        let errs2 = parse(&tokens2).unwrap_err();
        assert!(
            errs2[0].message.contains("found `}`") || errs2[0].message.contains("found end of line"),
            "got: {}",
            errs2[0].message
        );
        assert!(!errs2[0].message.contains("NEWLINE"), "got: {}", errs2[0].message);

        let tokens3 = lexer::lex("struct Bad {\n  x y\n}\n").unwrap();
        let errs3 = parse(&tokens3).unwrap_err();
        assert!(errs3[0].message.contains("found `y`"), "got: {}", errs3[0].message);
        assert!(!errs3[0].message.contains("ident("), "got: {}", errs3[0].message);
    }

    #[test]
    fn sync_stmt_skips_balanced_braces_in_bad_if_and_when() {
        let src = r#"
fn main(x: int) {
    if a b {
        print(1)
    }
    when x {
        1 + 2 {
            print(2)
        }
        0 {
            print(0)
        }
    }
    print(3)
}
"#;
        let tokens = lexer::lex(src).unwrap();
        let (prog, errs) = parse_with_recovery(&tokens);
        assert_eq!(errs.len(), 2, "expected only 2 errors (no cascade), got {errs:?}");
        assert_eq!(prog.items.len(), 1);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn main");
        };
        // `when` and trailing `print(3)` should still be parsed inside `fn main`.
        assert_eq!(f.body.stmts.len(), 2);
    }

    #[test]
    fn negative_number_patterns_in_when() {
        let src = r#"
fn sign(x: int, y: float) -> int {
    when x {
        -1 { return -1 }
        0 { return 0 }
        _ { return 1 }
    }
    when y {
        -2.5 { return 2 }
        _ { return 0 }
    }
}
"#;
        let prog = parse_src(src);
        let tree = prog.format_tree();
        assert!(tree.contains("Arm -1"));
        assert!(tree.contains("Arm -2.5"));
    }

    #[test]
    fn deep_nesting_reports_error_instead_of_stack_overflow() {
        let cases = [
            format!("fn deep() {{ let x = {}1{} }}\n", "(".repeat(20_000), ")".repeat(20_000)),
            format!("fn deep() {} {}\n", "{".repeat(20_000), "}".repeat(20_000)),
            format!("fn deep(x: {}int{}) {{}}\n", "[".repeat(20_000), "]".repeat(20_000)),
            format!("fn deep(x: {}int) {{}}\n", "&".repeat(20_000)),
        ];

        for src in cases {
            let tokens = lexer::lex(&src).unwrap();
            let errs = parse(&tokens).expect_err("expected depth limit error");
            assert!(
                errs.iter().any(|d| d.message.contains("nesting depth limit")),
                "got {errs:?}"
            );
        }
    }

    #[test]
    fn rejects_non_place_assignment_targets() {
        let tokens = lexer::lex("fn f() {\n  1 + 2 = 3\n  foo() = 1\n}\n").unwrap();
        let errs = parse(&tokens).expect_err("expected invalid assignment target errors");
        assert_eq!(errs.len(), 2, "got {errs:?}");
        assert!(errs.iter().all(|d| d.message.contains("invalid assignment target")));

        // Valid places still parse cleanly
        parse_src("fn ok(p: &mut int) {\n  *p = 42\n  u.age = 1\n  xs[0] += 2\n}\n");
    }

    #[test]
    fn multiline_leading_dot_method_chains() {
        let src = r#"
fn chain(line: &str) -> &str {
    let name = line
        // strip whitespace
        .trim()
        .slice(0, 5) else line
    if line
        .trim()
        .len() > 0 {
        return name
    }
    return line
}
"#;
        let prog = parse_src(src);
        let Item::Fn(f) = &prog.items[0] else {
            panic!("expected fn");
        };
        assert_eq!(f.body.stmts.len(), 3);
        let StmtKind::Let { value, .. } = &f.body.stmts[0].kind else {
            panic!("expected let");
        };
        assert!(matches!(value.kind, ExprKind::ElseValue { .. }));

        // Standalone leading `.` after `return` must NOT attach to `return`
        let bad = lexer::lex("fn bad() {\n  return\n  .foo\n}\n").unwrap();
        assert!(parse(&bad).is_err());
    }

    #[test]
    fn parses_fixed_array_types_and_repeat_literals() {
        let src = r#"
struct Grid {
    cells: [[u8; 4]; 3]
    empty: [int; 0]
}

fn demo(p: &mut [int; 4]?) {
    let a: [int; 3] = [1, 2, 3]
    let b = [0u8; 256]
    let c = [0; 4usize]
}
"#;
        let prog = parse_src(src);
        let Item::Struct(s) = &prog.items[0] else {
            panic!("expected struct");
        };
        assert!(matches!(
            s.fields[0].ty.kind,
            TypeKind::Array { len: 3, .. }
        ));
        assert!(matches!(
            s.fields[1].ty.kind,
            TypeKind::Array { len: 0, .. }
        ));

        let Item::Fn(f) = &prog.items[1] else {
            panic!("expected fn");
        };
        assert!(matches!(
            f.params[0].ty.kind,
            TypeKind::Optional(ref inner)
                if matches!(
                    inner.kind,
                    TypeKind::Ref {
                        mutable: true,
                        inner: ref arr
                    } if matches!(arr.kind, TypeKind::Array { len: 4, .. })
                )
        ));
        let StmtKind::Let { value, .. } = &f.body.stmts[1].kind else {
            panic!("expected let");
        };
        assert!(matches!(value.kind, ExprKind::ArrayRepeat { len: 256, .. }));

        // Invalid array lengths must fail cleanly
        for bad in [
            "fn f() { let a: [int; -1] = [] }",
            "fn f() { let a = [0; x] }",
            "fn f() { let a = [0; 4u8] }",
            "fn f() { let a = [0; 999999999] }",
        ] {
            let tokens = lexer::lex(bad).unwrap();
            assert!(parse(&tokens).is_err(), "expected error for `{bad}`");
        }
    }
}
