//! `impl Hashable`: what counts of a value when it is the key of a map.
//!
//! The trait can't say what `key` gives, because that is different for each type. So this reads its signature. A map then
//! takes what `key` gives in place of the value, to find its place and to compare it with others. See
//! `TypeRegistry::own_key`.

use super::map_keys::{Instead, key_instead, key_of_field, why_no_key, with_way};
use super::*;
use crate::names::without_impl;
use crate::types::{Compared, EQUALS, HASHABLE, KEY, NoKey, OwnKey, WhyNoKey};
use std::collections::BTreeSet;

/// Whether an `impl` of this trait can have the function `name`, although the trait itself doesn't say so.
pub(super) fn is_key(of_trait: &str, name: &str) -> bool {
    of_trait == HASHABLE && name == KEY
}

impl ProgramChecker<'_> {
    /// Notes what an `impl Hashable` says, and reports a `key` with a wrong signature.
    pub(super) fn read_own_key(&mut self, i: &ImplDecl, owner: &str) {
        if i.trait_name() != Some(HASHABLE) {
            return;
        }
        let key = i.functions.iter().find(|f| without_impl(&f.name.name) == KEY);
        let mut wrong = key.and_then(wrong_key);
        if key.is_none()
            && let Some(own) = self.own_function(owner, KEY, i)
        {
            let message = format!("`{}` has a function `key`, but this `impl` doesn't say whether that counts", short(owner));
            let found = Diagnostic::error(message, i.head())
                .with_code("own-key")
                .with_label(own, "defined here")
                .with_note("an empty `impl Hashable` says that all fields count")
                .with_help("write `key` in this `impl` and not in the type, or give the other one another name");
            wrong = Some(found);
        }
        let own = OwnKey {
            at: i.head(),
            function: key.map(|f| f.name.name.clone()),
            params: i.type_params.iter().map(|param| param.name.clone()).collect(),
            gives: key.and_then(|f| f.return_type.clone()),
            is_wrong: wrong.is_some(),
        };
        self.registry.own_keys.insert(owner.to_string(), own);
        self.diagnostics.extend(wrong);
    }

    /// Reports each `impl Hashable` for a type that still can't be a key, because of what `key` gives or, without one, because
    /// of a field. For a generic type, only the actual types tell, so that is reported where it is used.
    pub(super) fn check_own_keys(&mut self) {
        let mut all: Vec<(String, OwnKey)> = self.registry.own_keys.iter().map(|(name, own)| (name.clone(), own.clone())).collect();
        all.sort_by_key(|(_, own)| own.at.start);
        for (owner, own) in all {
            if own.is_wrong || self.registry.generic_types.contains_key(&owner) {
                continue;
            }
            let ty = traits::type_named(&self.registry, &owner);
            let Some(found) = self.registry.no_key(&ty) else { continue };
            let error = match &own.gives {
                Some(gives) => self.wrong_result(&ty, &found, gives),
                None => self.wrong_field(&owner, &ty, &found, own.at),
            };
            self.report(error);
            if let Some(own) = self.registry.own_keys.get_mut(&owner) {
                own.is_wrong = true;
            }
        }
    }

    /// The error for the `key` of the type `owner`, which gives something that can't be a key.
    fn wrong_result(&self, owner: &Type, found: &NoKey, gives: &TypeExpr) -> Diagnostic {
        let given = found.fields.first().map_or(&found.ty, |first| &first.ty);
        let error = Diagnostic::error(format!("`key` can't give a `{given}`"), gives.span).with_code("own-key");
        let help = match found.why {
            WhyNoKey::KeyGivesItself => Some(match key_of_field(&self.registry, owner) {
                Some((field, function)) => format!("give what counts, for example only `{field}`: `{function}`"),
                None => "give a number or a text that is in it".to_string(),
            }),
            _ => {
                // Most often, `key` gives a field. Without one of this type, nobody knows the code for the value.
                let fields = TypeRegistry::named(owner).and_then(|name| self.registry.structs.get(name)).map(|def| &def.fields);
                let field = fields.and_then(|all| all.iter().find(|(_, ty, _)| ty == given.behind_pointers()));
                let value = field.map(|(field, ..)| format!("self.{field}"));
                let instead = key_instead(&self.registry, given, found.why, gives.span, value.as_deref());
                instead.map(|Instead { what, key, code }| {
                    let code = code.filter(|_| value.is_some()).map_or(String::new(), |code| format!(", with `{code}`"));
                    format!("give {what} instead: `-> {key}`{code}")
                })
            }
        };
        with_way(error, found, 1).with_note(why_no_key(found)).with_some_help(help)
    }

    /// The error for an empty `impl Hashable` although not every field can count.
    fn wrong_field(&self, owner: &str, ty: &Type, found: &NoKey, at: Span) -> Diagnostic {
        let owner = short(owner);
        let but = match (found.fields.first(), found.why) {
            (Some(field), _) => format!("`{}` can't", field.name),
            (None, WhyNoKey::OwnEquals) => format!("the `equals` of `{owner}` may look at only some"),
            (None, _) => format!("not every one of `{owner}` can"),
        };
        let message = format!("an empty `impl Hashable` says that all fields count, but {but}");
        let help = map_keys::key_to_write(&self.registry, ty)
            .unwrap_or_else(|| format!("say what counts: `impl Hashable for {owner} {{ fn key(&self) -> ... {{ ... }} }}`"));
        with_way(Diagnostic::error(message, at).with_code("own-key"), found, 0)
            .with_note(why_no_key(found))
            .with_help(help)
    }
}

/// What is wrong with the signature of a `key`.
fn wrong_key(f: &FnDecl) -> Option<Diagnostic> {
    let is_read = |p: &Param| matches!(p.ty.kind, TypeKind::Ref { mutable: false, .. });
    let (message, at) = match (f.has_self, f.params.as_slice()) {
        (true, [this, ..]) if !is_read(this) => ("`key` only looks at the value, so it takes `&self`", this.span),
        (true, [_, more, ..]) => ("`key` takes nothing but `&self`", more.span),
        (false, _) => ("`key` has to take `&self`", f.name.span),
        _ => match (&f.error_type, f.type_params.first(), &f.return_type) {
            (Some(error), ..) => ("`key` can't fail", error.span),
            (_, Some(param), _) => ("`key` gives one type, so it has no type parameters", param.span),
            (.., None) => ("`key` has to give what counts", f.name.span),
            (.., Some(ty)) if matches!(ty.kind, TypeKind::Ref { mutable: true, .. }) => {
                ("`key` only looks at the value, so it can't give a `&mut`", ty.span)
            }
            _ => return None,
        },
    };
    let help = "write it like this: `fn key(&self) -> int { return self.id }`, with the type of what counts";
    Some(Diagnostic::error(message, at).with_code("impl-signature").with_help(help))
}

impl FnChecker<'_> {
    /// Checks that a map can have keys of the type `key` in generic code, where only the limits tell, and notes the
    /// functions that looking for such a key calls.
    pub(super) fn check_key(&mut self, key: &Type, at: Span) {
        if !self.registry.limited.is_empty()
            && let Some(found) = self.registry.no_key(key)
            && found.why == WhyNoKey::Limit
        {
            // The type of a variable is checked where it is written.
            let error = wrong_map_key(self.registry, key, None, at);
            if !self.diagnostics.iter().any(|other| other.code == error.code && other.message == error.message) {
                self.report(error);
            }
        }
        self.use_keys(self.registry.by_key(key), at);
    }

    /// Notes that something at `span` compares two values, which can call the `equals` or the `key` of a type.
    pub(super) fn use_compared(&mut self, compared: Compared, span: Span) {
        for owner in compared.by_equals {
            if let Some(sig) = self.registry.functions.get(&format!("{owner}.{EQUALS}")) {
                self.findings.reached.push(sig.places.name);
            }
            self.use_by_itself(&owner, EQUALS, span);
        }
        self.use_keys(compared.by_key, span);
    }

    fn use_keys(&mut self, functions: BTreeSet<String>, at: Span) {
        for function in functions {
            if let Some((owner, name)) = function.rsplit_once('.') {
                self.use_by_itself(owner, name, at);
            }
        }
    }
}
